use crate::audio::{self, Audio};
use crate::files::{FileCleanup, Files};
use crate::network::{Incoming, Network};
use crate::screen::{Screens, Signal};
use crate::{
    Command, Error, LocalRoom, MemberState, NetworkConfig, Request, RoomSnapshot, Shared, Snapshot,
    logging,
};
use bork_core::room::{FileCommand, FileError};
use bork_core::{
    protocol::{MAX_DATAGRAM, RoomKeys},
    room::{Action, Input, Room},
};
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio::time::{sleep_until, timeout};

fn unix_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

struct Active {
    local: Arc<LocalRoom>,
    audio: Audio,
    files: Files,
    screens: Screens,
    core: Room,
    net: Network,
    actions: Vec<Action>,
}

impl Active {
    fn open(
        local: LocalRoom,
        config: &NetworkConfig,
        mode: audio::Mode,
        state: &Snapshot,
    ) -> Result<Self, Error> {
        let mut seed = [0; 32];
        getrandom::fill(&mut seed).map_err(crate::RoomError::Random)?;
        let core = Room::new(&local.invite, local.peer_id(), seed, Instant::now());
        let net = Network::start(config, &RoomKeys::derive(&local.invite), local.peer_id())?;
        let mut active = Self {
            local: Arc::new(local),
            audio: Audio::open(mode, &state.settings, &state.local)?,
            files: Files::new(),
            screens: Screens::default(),
            core,
            net,
            actions: vec![],
        };
        active.apply(Input::Addresses(active.net.addresses()));
        active.apply(Input::Member(state.local.clone()));
        Ok(active)
    }

    fn snapshot(&self) -> RoomSnapshot {
        let members: Vec<_> = self.core.members().collect();
        let connected = members.iter().any(|p| p.rtt.is_some());
        RoomSnapshot {
            name: self.local.name().to_owned(),
            id: self.local.peer_id(),
            listen: self.net.endpoint.addr,
            members,
            transfers: self.core.transfers().cloned().collect(),
            chat: self.core.chat().clone(),
            share: self.screens.status.clone(),
            watching: self.screens.selected(),
            stage: self.net.stage(connected, !self.core.hints().is_empty()),
            via_tunnel: self.net.via_tunnel,
        }
    }

    fn describe_media(&self, report: &mut crate::Diagnostics) {
        self.audio.describe(report);
        (report.audio_send_expired, report.video_send_expired) = self.net.endpoint.expired_media();
    }

    fn describe(&self, report: &mut crate::Diagnostics) {
        self.net.describe(report);
        self.describe_media(report);
        report.remote = self.core.hints().clone();
        report.prediction_rounds = self.core.prediction_rounds();
        let mut connected = false;
        for member in self.core.members() {
            connected |= member.rtt.is_some();
            report.connections.push(format!(
                "{} {:?} RTT {:?}",
                member.id, member.path, member.rtt
            ));
        }
        report.stage = self.net.stage(connected, !report.remote.is_empty());
    }

    fn apply(&mut self, input: Input<'_>) -> bool {
        self.core.handle(Instant::now(), input, &mut self.actions);
        self.dispatch()
    }

    fn file_command(&mut self, command: Command) -> Result<(), Error> {
        let (request, attachment) = match command {
            Command::OfferFile { room, .. } | Command::AcceptFile { room, .. }
                if room != self.local.peer_id() =>
            {
                return Err(Error::NotJoined);
            }
            Command::OfferFile { id, peer, path, .. } => {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or(Error::File(FileError::InvalidName))?
                    .to_owned();
                (
                    FileCommand::Offer {
                        id,
                        peer,
                        name,
                        sent_at: unix_millis(),
                    },
                    Some((id, path, crate::SaveMode::Create)),
                )
            }
            Command::AcceptFile { id, path, mode, .. } => {
                (FileCommand::Accept(id), Some((id, path, mode)))
            }
            Command::RejectFile(id) => (FileCommand::Reject(id), None),
            Command::CancelFile(id) => (FileCommand::Cancel(id), None),
            _ => unreachable!(),
        };
        self.core
            .file_command(Instant::now(), request, &mut self.actions)
            .map_err(Error::File)?;
        if let Some((id, path, mode)) = attachment {
            self.files.attach(id, path, mode);
        }
        self.dispatch();
        Ok(())
    }

    fn dispatch(&mut self) -> bool {
        let mut changed = false;
        let mut cleanup = FileCleanup::default();
        for action in self.actions.drain(..) {
            match action {
                Action::Send {
                    to,
                    packet,
                    delivery,
                } => self.net.endpoint.enqueue(to, packet, delivery),
                Action::SendVideo {
                    targets,
                    packet,
                    deadline,
                    parity,
                } => {
                    self.net
                        .endpoint
                        .enqueue_video(targets, packet, deadline, parity);
                }
                Action::Changed => changed = true,
                Action::VoiceTargets(available) => {
                    self.audio.set_voice_targets(available);
                    if !available {
                        // 已交给 UDP 队列的本机语音不再受采集代次检查。
                        self.net.endpoint.mute();
                    }
                }
                // Opus 停讲时仍有心跳。没有音频占用出口时，队列变短不能说明带宽已恢复。
                Action::VoiceFeedback(_) if !self.net.endpoint.audio_active() => {}
                Action::VoiceFeedback(feedback) => {
                    self.audio
                        .voice_feedback(feedback, self.net.endpoint.bulk_constrained());
                }
                Action::RequestKeyFrame => self.screens.request_key(),
                Action::Forget(id) => {
                    self.audio.forget(id);
                    changed = true;
                }
                Action::Audio(packet) => self.audio.receive(packet),
                Action::FileIo(id, job) => self.files.run(id, job, &mut cleanup),
                Action::Video {
                    source,
                    screen,
                    unit,
                    chunk,
                } => self.screens.deliver(source, screen, unit, chunk),
            }
        }
        self.net.endpoint.probe_upload(&mut self.core);
        self.net.endpoint.flush();
        #[cfg(windows)]
        {
            changed |= self.recover_static_frame();
        }
        if changed {
            self.screens.sync_screen(self.core.screen());
            self.sync_viewer();
            #[cfg(windows)]
            self.negotiate();
        }
        changed
    }

    fn sync_viewer(&mut self) {
        let Some((peer, current)) = self.screens.selected() else {
            return;
        };
        match self.core.screen_of(peer) {
            Some(screen) if screen.stream == current => return,
            Some(screen) => {
                tracing::info!(%peer, format = ?screen.format, "跟随新的共享画面");
                self.screens.follow(screen);
            }
            None => {
                tracing::info!(%peer, "共享已结束，停止观看");
                self.screens.detach();
            }
        }
        self.select_stream();
    }

    fn select_stream(&mut self) {
        let remote = self
            .screens
            .selected()
            .filter(|(peer, _)| *peer != self.local.peer_id());
        self.audio.select_screen(remote);
        self.advertise_viewer();
        #[cfg(windows)]
        self.negotiate();
    }

    fn advertise_viewer(&mut self) {
        let owner = self.screens.selected().map(|(id, _)| id);
        self.apply(match owner {
            Some(id) if id != self.local.peer_id() => {
                Input::WatchWithCodecs(id, self.screens.decoders())
            }
            _ => Input::Watch(None),
        });
    }

    #[cfg(windows)]
    fn negotiate(&mut self) {
        if self.core.screen().is_none_or(|s| s.paused) {
            return;
        }
        let local = self
            .screens
            .selected()
            .is_some_and(|(id, _)| id == self.local.peer_id())
            .then(|| self.screens.decoders());
        self.screens.set_codecs(self.core.viewer_codecs(), local);
    }

    fn watch(&mut self, peer: crate::PeerId) -> Result<crate::VideoReader, Error> {
        let screen = self.core.screen_of(peer).ok_or(Error::ScreenUnavailable)?;
        let local = peer == self.local.peer_id();
        tracing::info!(%peer, local, format = ?screen.format, paused = screen.paused, "开始观看共享画面");
        let reader = self.screens.watch(peer, screen, local);
        self.select_stream();
        Ok(reader)
    }

    #[cfg(windows)]
    fn recover_static_frame(&mut self) -> bool {
        // 静止窗口没有下一帧。先把这次过期交给画质控制，再决定是否请求关键帧。
        let Some(stream) = self.net.endpoint.take_drained_video_loss() else {
            return false;
        };
        if self
            .core
            .screen()
            .is_none_or(|s| s.stream != stream || s.paused)
        {
            return false;
        }
        let sample = self.net.endpoint.video_feedback(
            &self.core,
            stream,
            self.screens.status.system_audio,
            true,
        );
        if self.apply_feedback(stream, sample) {
            return true;
        }
        self.screens.request_key();
        false
    }

    #[cfg(windows)]
    fn adjust_share(&mut self, key: bool) -> bool {
        use crate::screen::Feedback;
        let Some(screen) = self.core.screen().filter(|s| !s.paused) else {
            return false;
        };
        let endpoint = &mut self.net.endpoint;
        let sample = endpoint.video_feedback(
            &self.core,
            screen.stream,
            self.screens.status.system_audio,
            false,
        );
        // 已过期的分片会使后续预测帧失效。同一轮积压只在队列回落后补一次关键帧。
        if key || matches!(sample.feedback, Feedback::Stable(_)) {
            let lost = endpoint.take_video_loss(screen.stream);
            if lost && !key {
                tracing::debug!(
                    expired_packets = sample.expired,
                    "视频分片已过期，队列回落后请求新关键帧"
                );
                self.screens.request_key();
            }
        }
        self.apply_feedback(screen.stream, sample)
    }

    #[cfg(windows)]
    fn apply_feedback(&mut self, stream: [u8; 16], sample: crate::screen::Observation) -> bool {
        if let Some(pressure) = self.screens.adjust(sample) {
            self.net.endpoint.clear_screen(stream);
            let changed = self.apply(Input::PauseScreen);
            sample.log_pause(pressure, self.core.screen_retry_in());
            return changed;
        }
        false
    }

    #[cfg(windows)]
    fn reconfigure_share(&mut self, next: Option<crate::VideoFormat>) {
        let Some(old) = self.core.screen() else {
            return;
        };
        self.net.endpoint.clear_screen(old.stream);
        let copies = self.core.stable_screen_targets();
        if copies > 0
            && next.is_some_and(|f| f.width > old.format.width || f.height > old.format.height)
        {
            let size = (u32::from(old.format.width), u32::from(old.format.height));
            self.net
                .endpoint
                .start_video_step(crate::screen::budget_for(size) * copies);
        }
    }

    fn screen_event(&mut self, event: Signal) -> bool {
        match &event {
            Signal::AudioReady => tracing::info!("开始共享系统声音"),
            Signal::AudioFailed(_) => tracing::warn!("系统声音采集失败"),
            Signal::Detached => {
                tracing::info!("停止观看共享画面");
                self.screens.detach();
                self.select_stream();
                return true;
            }
            Signal::Decoders => {
                if self
                    .screens
                    .selected()
                    .is_some_and(|(id, _)| id == self.local.peer_id())
                {
                    #[cfg(windows)]
                    self.negotiate();
                    self.screens.request_key();
                } else {
                    self.advertise_viewer();
                }
                return false;
            }
            _ => {}
        }
        let Some(input) = self.screens.receive(self.local.peer_id(), event) else {
            return true;
        };
        // 在交给本机预览后再决定是否暂停发送，避免预览缺少一张参考帧。
        #[cfg(windows)]
        match &input {
            Input::Video(frame) if self.adjust_share(frame.meta.key) => return true,
            Input::Screen(next) => self.reconfigure_share(*next),
            _ => {}
        }
        let reconfigure = matches!(input, Input::Screen(_));
        let changed = self.apply(input);
        // 启动采集失败时，核心中的画面可能一直为空，界面仍需结束等待并显示错误。
        changed || reconfigure
    }

    fn stage_changed(&self, snapshot: &Snapshot) -> bool {
        // Tracker 续期仍更新候选和诊断。已连接时，路径变化由核心单独通知。
        snapshot.room.as_ref().is_some_and(|room| {
            room.stage != crate::Stage::Connected
                && room.stage != self.net.stage(false, !self.core.hints().is_empty())
        })
    }

    async fn process(&mut self, snapshot: &Snapshot) -> io::Result<bool> {
        let mut buf = [0; MAX_DATAGRAM + 1];
        let deadline = self.net.endpoint.prepare_bulk(&mut self.core);
        tokio::select! {
            biased;
            _ = sleep_until(deadline.into()) => Ok(self.apply(Input::Tick)),
            audio = self.audio.next() => match audio {
                audio::Change::Frame(input) => Ok(self.apply(input)),
                audio::Change::Status => Ok(true),
            },
            event = self.screens.next() => Ok(self.screen_event(event)),
            result = self.files.next() => Ok(self.apply(result)),
            result = self.net.wait(&mut buf) => match result? {
                Incoming::Packet(from, n) => Ok(self.apply(Input::Packet { from, data: &buf[..n] })),
                Incoming::Discovery(input) => Ok(self.apply(input) || self.stage_changed(snapshot)),
                Incoming::Status => Ok(self.stage_changed(snapshot)),
                Incoming::Flush => Ok(self.dispatch()),
            }
        }
    }

    async fn close(mut self, closing: &mut tokio::task::JoinSet<()>) {
        self.net.shutdown(closing);
        self.screens.stop(None);
        self.files.stop();
        let audio = self.audio.stop();
        self.net.endpoint.clear();
        self.apply(Input::Leave);
        let endpoint = &mut self.net.endpoint;
        let _ = timeout(Duration::from_secs(1), async {
            while endpoint.pending() && endpoint.writable().await.is_ok() {
                endpoint.flush();
            }
        })
        .await;
        if let Some(handle) = audio {
            let _ = tokio::task::spawn_blocking(move || handle.join()).await;
            let mut report = crate::Diagnostics::default();
            self.describe_media(&mut report);
            tracing::info!("本次通话统计 {}", report.media_report());
        }
    }
}

struct Worker {
    config: NetworkConfig,
    store: crate::profile::Writer,
    mode: audio::Mode,
    shared: Shared,
    active: Option<Active>,
    snapshot: Snapshot,
    system_language: String, // 移动宿主可提供应用首选语言，可能与底层系统属性不同。
    ptt: crate::ptt::Listener,
    closing: tokio::task::JoinSet<()>,
}

impl Worker {
    fn publish(&mut self) {
        self.snapshot.room = self.active.as_ref().map(|active| {
            let room = active.snapshot();
            logging::room_changed(self.snapshot.room.as_ref(), &room);
            if let Some(old) = &self.snapshot.room
                && old.members.len() != room.members.len()
            {
                active
                    .audio
                    .notify(if room.members.len() > old.members.len() {
                        audio::Cue::Joined
                    } else {
                        audio::Cue::Left
                    });
            }
            room
        });
        let audio = self
            .active
            .as_ref()
            .map(|a| a.audio.status())
            .unwrap_or_default();
        logging::audio_changed(&self.snapshot.audio, &audio);
        self.snapshot.audio = audio;
        let audio = &self.snapshot.audio;
        if !self.snapshot.local.muted && !audio.capture && (audio.running || audio.error.is_some())
        {
            // 麦克风启动失败时同步成员状态，防止重新插入设备后在用户不知情时开麦。
            tracing::warn!("麦克风不可用，自动静音");
            let _ = self.update_member(Command::SetCaptureMuted(true));
        }
        let room = self.active.as_ref().map(|active| &active.local);
        self.shared.publish(self.snapshot.clone(), room);
    }

    fn join(&mut self, room: LocalRoom) -> Result<(), Error> {
        if self.active.is_some() {
            return Err(Error::AlreadyJoined);
        }
        if self.snapshot.preferences.ptt {
            self.snapshot.local.muted = true;
        }
        let active = Active::open(room, &self.config, self.mode, &self.snapshot)?;
        tracing::info!(peer = %active.local.peer_id(), listen = %active.net.endpoint.addr,
            muted = self.snapshot.local.muted, playback_muted = self.snapshot.local.playback_muted,
            ptt = self.snapshot.preferences.ptt, "进入房间");
        self.store.remember(&active.local, &mut self.snapshot);
        self.active = Some(active);
        self.bind_ptt();
        self.snapshot.network_error = None;
        Ok(())
    }

    async fn leave(&mut self) {
        if let Some(active) = self.active.take() {
            self.ptt = crate::ptt::Listener::default();
            self.snapshot.ptt_error = None;
            if self.snapshot.preferences.ptt {
                self.snapshot.local.muted = true;
            }
            active.close(&mut self.closing).await;
            tracing::info!("离开房间");
        }
    }

    fn bind_ptt(&mut self) {
        self.snapshot.ptt_error = None;
        self.ptt = crate::ptt::Listener::start(
            &self.snapshot.preferences,
            self.active.is_some() && self.mode == audio::Mode::Native,
        );
    }

    fn key_changed(&mut self, pressed: crate::ptt::Pressed) {
        let muted = match pressed {
            Ok(down) => !down,
            Err(message) => {
                tracing::warn!(reason = ?message, "按键说话监听失败");
                self.snapshot.ptt_error = Some(message);
                true
            }
        };
        if self.snapshot.local.muted != muted {
            let _ = self.update_member(Command::SetCaptureMuted(muted));
        }
        self.publish();
    }

    async fn execute(&mut self, command: Command) -> Result<(), Error> {
        match command {
            Command::Create(name) => {
                tracing::info!("创建房间");
                self.join(LocalRoom::create(&name)?)
            }
            Command::Join(raw) => {
                tracing::info!("通过邀请加入房间");
                self.join(LocalRoom::from_invite(&raw)?)
            }
            Command::StartScreen {
                source,
                system_audio,
            } => {
                tracing::info!(kind = ?source.kind, system_audio, "请求开始屏幕共享");
                self.active
                    .as_mut()
                    .ok_or(Error::NotJoined)?
                    .screens
                    .start(source, system_audio)
            }
            Command::StopScreen => {
                tracing::info!("收到停止屏幕共享的指令");
                self.active
                    .as_mut()
                    .ok_or(Error::NotJoined)?
                    .screen_event(Signal::Ended(None));
                Ok(())
            }
            Command::Rejoin(id) => {
                tracing::info!("通过历史记录加入房间");
                self.join(self.store.rejoin(id)?)
            }
            Command::ForgetRoom(id) => {
                self.store.remove(id, &mut self.snapshot);
                Ok(())
            }
            Command::SetPreferences(next) => self.set_preferences(next),
            Command::SystemLanguage(name) => {
                self.snapshot.locale = self.snapshot.preferences.language.resolve(&name);
                self.system_language = name;
                Ok(())
            }
            Command::SendChat {
                room,
                peer,
                text,
                image,
            } => {
                let active = self
                    .active
                    .as_mut()
                    .filter(|active| active.local.peer_id() == room)
                    .ok_or(Error::NotJoined)?;
                active
                    .core
                    .send_chat(Instant::now(), unix_millis(), peer, text, image)
                    .map_err(Error::Chat)
            }
            file @ (Command::OfferFile { .. }
            | Command::AcceptFile { .. }
            | Command::CancelFile(_)
            | Command::RejectFile(_)) => self
                .active
                .as_mut()
                .ok_or(Error::NotJoined)?
                .file_command(file),
            Command::AudioSession {
                active,
                capture_allowed,
            } => self.audio_session(active, capture_allowed),
            Command::SetAudio(settings) => {
                self.set_audio(settings);
                Ok(())
            }
            Command::Leave => {
                self.leave().await;
                Ok(())
            }
            toggle @ (Command::SetCaptureMuted(_) | Command::SetPlaybackMuted(_)) => {
                self.manual_mute(toggle)
            }
            other => self.update_member(other),
        }
    }

    fn set_preferences(&mut self, next: crate::Preferences) -> Result<(), Error> {
        let previous = &self.snapshot.preferences;
        let rebind = previous.ptt != next.ptt || (next.ptt && previous.ptt_key != next.ptt_key);
        if rebind {
            tracing::info!(enabled = next.ptt, "调整按键说话设置");
            self.update_member(Command::SetCaptureMuted(next.ptt))?;
        }
        if self.snapshot.preferences.language != next.language {
            self.snapshot.locale = next.language.resolve(&self.system_language);
        }
        self.snapshot.preferences = next;
        if rebind {
            self.bind_ptt();
        }
        self.store.save(&self.snapshot);
        Ok(())
    }

    fn audio_session(&mut self, active: bool, capture_allowed: bool) -> Result<(), Error> {
        let previous = &self.snapshot.settings;
        if (!previous.suspended, previous.allow_capture) != (active, capture_allowed) {
            tracing::info!(active, capture_allowed, "系统音频会话变化");
        }
        self.snapshot.settings.allow_capture = capture_allowed;
        self.snapshot.settings.suspended = !active;
        // 中断时先使待发语音失效。恢复设备后由用户显式开启麦克风。
        if !active || !capture_allowed {
            self.update_member(Command::SetCaptureMuted(true))?;
        }
        if let Some(room) = &self.active {
            room.audio.configure(self.snapshot.settings.clone(), true);
        }
        Ok(())
    }

    fn set_audio(&mut self, mut settings: crate::AudioSettings) {
        settings.allow_capture = self.snapshot.settings.allow_capture;
        settings.suspended = self.snapshot.settings.suspended;
        settings.capture_gain = settings.capture_gain.min(200);
        settings.playback_gain = settings.playback_gain.min(200);
        let old = &self.snapshot.settings;
        if old.input != settings.input || old.output != settings.output {
            tracing::info!(
                input_changed = old.input != settings.input,
                output_changed = old.output != settings.output,
                default_input = settings.input.is_empty(),
                default_output = settings.output.is_empty(),
                "切换音频设备"
            );
        }
        if (old.echo, old.noise, old.normalize)
            != (settings.echo, settings.noise, settings.normalize)
        {
            tracing::info!(
                echo = settings.echo,
                noise = settings.noise,
                normalize = settings.normalize,
                "调整语音处理"
            );
        }
        if let Some(active) = &self.active {
            active.audio.configure(settings.clone(), false);
        }
        self.snapshot.settings = settings;
        self.store.save(&self.snapshot);
    }

    // PTT、设备中断和权限变化也会更新成员的静音状态，只有手动操作需要播放提示音。
    fn manual_mute(&mut self, command: Command) -> Result<(), Error> {
        let mic = matches!(command, Command::SetCaptureMuted(_));
        let muted = |local: &MemberState| {
            if mic {
                local.muted
            } else {
                local.playback_muted
            }
        };
        let previous = muted(&self.snapshot.local);
        self.update_member(command)?;
        let current = muted(&self.snapshot.local);
        if current == previous {
            return Ok(());
        }
        tracing::info!(
            muted = self.snapshot.local.muted,
            playback_muted = self.snapshot.local.playback_muted,
            "手动切换静音"
        );
        if let Some(active) = &self.active {
            active.audio.notify(if current {
                audio::Cue::Muted
            } else {
                audio::Cue::Unmuted
            });
        }
        Ok(())
    }

    fn update_member(&mut self, command: Command) -> Result<(), Error> {
        let persist = matches!(command, Command::SetNickname(_));
        let local = &mut self.snapshot.local;
        match command {
            Command::SetNickname(name) => {
                *local = MemberState::new(&name, local.muted, local.playback_muted)
                    .ok_or(Error::InvalidNickname)?;
            }
            Command::SetCaptureMuted(muted) => {
                local.muted = muted
                    || self.snapshot.settings.suspended
                    || !self.snapshot.settings.allow_capture
                    || (self.snapshot.audio.running && !self.snapshot.audio.capture)
            }
            Command::SetPlaybackMuted(muted) => local.playback_muted = muted,
            _ => unreachable!(),
        }
        if let Some(active) = &mut self.active {
            active.audio.set_muted(local);
            if local.muted {
                active.net.endpoint.mute();
            }
            active.apply(Input::Member(local.clone()));
        }
        if persist {
            self.store.save(&self.snapshot);
        }
        Ok(())
    }

    async fn request(&mut self, req: Request) -> bool {
        match req {
            Request::Run(cmd, reply) => {
                let result = self.execute(cmd).await;
                match &result {
                    Ok(()) => self.publish(),
                    Err(err) => logging::command_failed(err),
                }
                let _ = reply.send(result);
            }
            Request::Diagnostics(reply) => {
                let mut report = crate::Diagnostics::new(&self.config);
                if let Some(active) = &self.active {
                    active.describe(&mut report);
                }
                let _ = reply.send(report);
            }
            Request::Watch(id, reply) => {
                let result = self
                    .active
                    .as_mut()
                    .ok_or(Error::NotJoined)
                    .and_then(|a| a.watch(id));
                if result.is_ok() {
                    self.publish();
                } else {
                    tracing::warn!(peer = %id, "无法观看共享画面");
                }
                let _ = reply.send(result);
            }
            Request::Stop => return false,
        }
        true
    }
}

pub(crate) async fn run(
    config: NetworkConfig,
    mode: audio::Mode,
    shared: Shared,
    mut commands: mpsc::Receiver<Request>,
    store: crate::profile::Store,
    snapshot: Snapshot,
) {
    let mut worker = Worker {
        config,
        store: store.writer(shared.clone()),
        mode,
        shared,
        active: None,
        snapshot,
        system_language: crate::system_language(),
        ptt: Default::default(),
        closing: Default::default(),
    };
    loop {
        let request = match &mut worker.active {
            None => commands.recv().await,
            Some(active) => tokio::select! {
                key = worker.ptt.next() => {
                    worker.key_changed(key);
                    continue;
                }
                request = commands.recv() => request,
                result = active.process(&worker.snapshot) => {
                    match result {
                        Ok(true) => worker.publish(),
                        Ok(false) => {}
                        Err(error) => {
                            tracing::warn!(kind = ?error.kind(), os_code = error.raw_os_error(), "网络错误，离开房间");
                            worker.snapshot.network_error = Some(error.to_string());
                            worker.leave().await;
                            worker.publish();
                        }
                    }
                    continue;
                }
            },
        };
        let Some(request) = request else {
            break;
        };
        if !worker.request(request).await {
            break;
        }
    }
    worker.leave().await;
    worker.store.close().await;
    let _ = timeout(Duration::from_secs(1), worker.closing.join_all()).await;
}
