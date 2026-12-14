import { For, Index, Show, createEffect, createMemo, createSignal, onCleanup, onMount } from "solid-js";
import * as Backend from "@wailsjs/go/app/App";
import {
  ClipboardSetText,
  Quit,
  WindowFullscreen,
  WindowIsFullscreen,
  WindowIsMaximised,
  WindowMinimise,
  WindowToggleMaximise,
  WindowUnfullscreen,
} from "@wailsjs/runtime/runtime";
import Room from "./Room";
import Settings from "./Settings";
import { appendIssue, collectStateIssues } from "./issues";
import { closePopoversEvent, nativePopoverOpen, nativePopoverSupported } from "./popover";
import { parseRoomHistory, roomHistoryStorageKey, withRecentRoom } from "./room-history";
import { createRemoteState } from "./sync";
import { languagePreference, locale, refreshSystemLanguage, t, translateMessage } from "./i18n";
import type { IssueContext, IssueInput, IssueRecord } from "./issues";
import type { RoomHistoryEntry } from "./room-history";
import type { ActionProps, AppState, FriendlyStatus, PushToTalkPreference } from "./types";

const maxInviteLength = 512;
const nicknameStorageKey = "bork.nickname";
const echoCancellationDisabledStorageKey = "bork.audio.echoCancellation.disabled";
const noiseSuppressionDisabledStorageKey = "bork.audio.noiseSuppression.disabled";
const remoteLoudnessNormalizationDisabledStorageKey = "bork.audio.remoteLoudnessNormalization.disabled";
const pushToTalkEnabledStorageKey = "bork.audio.pushToTalk.enabled";
const pushToTalkKeyStorageKey = "bork.audio.pushToTalk.key";
const defaultPushToTalkKey = "Backquote";

function hasNativeWindowBridge() {
  const host = window as typeof window & {
    chrome?: { webview?: { postMessage?: unknown } };
    webkit?: { messageHandlers?: { external?: { postMessage?: unknown } } };
  };
  return typeof host.chrome?.webview?.postMessage === "function"
    || typeof host.webkit?.messageHandlers?.external?.postMessage === "function";
}

function closeOpenPopovers() {
  const focused = document.activeElement;
  document.dispatchEvent(new Event(closePopoversEvent));
  if (nativePopoverSupported) {
    document.querySelectorAll<HTMLElement>("[popover]:not([popover='manual'])").forEach((popover) => {
      if (nativePopoverOpen(popover)) popover.hidePopover();
    });
  }
  if (focused instanceof HTMLElement && focused.isConnected) focused.focus({ preventScroll: true });
}

function humanStatus(state: AppState): FriendlyStatus {
  if (!state.room) return {};
  if (!state.diagnostics.listenAddress) {
    return {
      title: t("正在准备连接"),
      detail: t("Bork 正在打开通信端口并检查网络环境。"),
    };
  }
  if (state.room.remotePeers.length > 0) return {};
  const stun = state.diagnostics.stun || [];
  const trackers = state.diagnostics.tracker || [];
  const hints = state.diagnostics.connectivity?.discoveryHints || [];
  if (hints.length > 0) {
    return {
      title: t("已获得候选地址，正在尝试直连"),
      detail: t("已收到远端地址并正在 UDP 打洞；若长时间无响应，请检查双方防火墙是否允许 Bork。"),
    };
  }
  if (trackers.length > 0 && trackers.every((tracker) => Boolean(tracker.error))) {
    return {
      title: t("Tracker 连接失败"),
      detail: t("暂时无法交换成员地址，请打开“设置 → 诊断”查看错误并复制诊断报告。"),
    };
  }
  if (trackers.some((tracker) => tracker.nextAnnounce && !tracker.error)) {
    return {
      title: t("已连接 Tracker，等待成员"),
      detail: t("请确认双方使用完全相同的邀请链接，并尽量使用相同版本的 Bork。"),
    };
  }
  if (state.diagnostics.stunEnabled && stun.length === 0) {
    return {
      title: t("正在检测公网地址"),
      detail: t("Bork 正在通过 STUN 检查公网连通性。"),
    };
  }
  return {
    title: t("正在寻找房间成员"),
    detail: state.diagnostics.trackerEnabled ? t("正在连接 Tracker 并搜索局域网成员。") : t("正在搜索局域网成员。"),
  };
}

export default function App() {
  createEffect(() => { document.documentElement.lang = locale(); });
  onMount(() => {
    const refreshLanguage = () => {
      if (languagePreference() === "auto") void refreshSystemLanguage();
    };
    window.addEventListener("languagechange", refreshLanguage);
    window.addEventListener("focus", refreshLanguage);
    onCleanup(() => {
      window.removeEventListener("languagechange", refreshLanguage);
      window.removeEventListener("focus", refreshLanguage);
    });
  });
  const [busy, setBusy] = createSignal(false);
  const [settingsOpen, setSettingsOpen] = createSignal(false);
  const [inviteCopied, setInviteCopied] = createSignal(false);
  const [nicknameStorageReady, setNicknameStorageReady] = createSignal(false);
  const [audioPreferencesStorageReady, setAudioPreferencesStorageReady] = createSignal(false);
  const [pushToTalk, setPushToTalk] = createSignal(readPushToTalkPreference());
  const customWindowControls = hasNativeWindowBridge();
  const [windowMaximised, setWindowMaximised] = createSignal(false);
  const [screenFullscreen, setScreenFullscreen] = createSignal(false);
  const [reportedIssues, setReportedIssues] = createSignal<IssueRecord[]>([]);
  const [lastAnnouncement, setLastAnnouncement] = createSignal("");
  const [attentionOpen, setAttentionOpen] = createSignal(false);
  const [roomHistory, setRoomHistory] = createSignal(readRoomHistory());
  let leaveRoomAction: (() => Promise<void>) | undefined;
  let nicknameRestoreStarted = false;
  let audioPreferencesRestoreStarted = false;
  let pushToTalkRestoreStarted = false;
  let copyTimer: number | undefined;
  let windowStateGeneration = 0;
  let nextIssueID = 0;
  let screenFullscreenOwned = false;
  let mainView: HTMLElement | undefined;
  let attentionButton: HTMLButtonElement | undefined;
  let settingsButton: HTMLButtonElement | undefined;
  const remote = createRemoteState(reportIssue);
  const state = remote.state;
  // Keep actions disabled until the first backend snapshot replaces the placeholder state.
  const ready = remote.ready;
  const inRoom = createMemo(() => Boolean(state().room));
  const friendly = createMemo(() => humanStatus(state()));
  const stateIssues = createMemo(() => collectStateIssues(state()));
  // New events go first so an older persistent warning cannot hide them below
  // the popover's initial viewport.
  const attentionItems = createMemo(() => [...reportedIssues(), ...stateIssues()]);
  createEffect(() => {
    // If an action also changed a persistent status, keep the status as the
    // single source. Otherwise the event could return after status recovery.
    const persistent = new Set(stateIssues().map((issue) => `${issue.type}\n${issue.message}`));
    setReportedIssues((current) => {
      const next = current.filter((issue) => !persistent.has(`${issue.type}\n${issue.message}`));
      return next.length === current.length ? current : next;
    });
  });
  createEffect(() => {
    if (attentionItems().length === 0) setAttentionOpen(false);
  });
  let previousRoomState = inRoom();
  onCleanup(() => window.clearTimeout(copyTimer));

  function reportIssue(input: IssueInput) {
    const message = input.message.replace(/^Error:\s*/, "").trim();
    if (!message) return;
    setReportedIssues((current) => appendIssue(current, { ...input, message }, `event:${++nextIssueID}`));
    // Clear first so an identical repeated error is announced again.
    setLastAnnouncement("");
    queueMicrotask(() => setLastAnnouncement(message));
  }

  function dismissIssue(id: string) {
    setReportedIssues((current) => current.filter((issue) => issue.id !== id));
  }

  function requestScreenFullscreen(fullscreen: boolean) {
    screenFullscreenOwned = fullscreen;
    setScreenFullscreen(fullscreen);
    if (fullscreen) WindowFullscreen();
    else WindowUnfullscreen();
  }

  function toggleScreenFullscreen() {
    requestScreenFullscreen(!screenFullscreen());
  }

  function exitScreenFullscreen() {
    if (screenFullscreenOwned) requestScreenFullscreen(false);
  }

  onMount(() => {
    const syncAfterResize = async () => {
      try {
        const fullscreen = await WindowIsFullscreen();
        setScreenFullscreen(fullscreen);
        if (!fullscreen) screenFullscreenOwned = false;
      } catch { /* runtime unavailable in browser previews */ }
    };
    window.addEventListener("resize", syncAfterResize);
    onCleanup(() => window.removeEventListener("resize", syncAfterResize));
  });

  onMount(() => {
    if (!customWindowControls) return;
    let active = true;
    let resizeTimer: number | undefined;
    const syncWindowState = async () => {
      const generation = ++windowStateGeneration;
      try {
        const maximised = await WindowIsMaximised();
        if (active && generation === windowStateGeneration) setWindowMaximised(maximised);
      } catch { /* runtime unavailable in browser previews */ }
    };
    const syncAfterResize = () => {
      window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(() => void syncWindowState(), 75);
    };
    void syncWindowState();
    window.addEventListener("resize", syncAfterResize);
    window.addEventListener("focus", syncWindowState);
    onCleanup(() => {
      active = false;
      window.clearTimeout(resizeTimer);
      window.removeEventListener("resize", syncAfterResize);
      window.removeEventListener("focus", syncWindowState);
    });
  });
  createEffect(() => {
    const current = inRoom();
    if (current === previousRoomState) return;
    previousRoomState = current;
    if (!current) {
      window.clearTimeout(copyTimer);
      setInviteCopied(false);
    } else {
      const name = state().room?.name;
      if (name) {
        void Backend.GetInvite().then((invite) => {
          if (invite) updateRoomHistory(withRecentRoom(roomHistory(), { name, invite, visitedAt: Date.now() }));
        }).catch(() => { /* history is optional */ });
      }
    }
    if (!settingsOpen()) queueMicrotask(() => mainView?.focus({ preventScroll: true }));
  });
  createEffect(() => {
    if (!ready() || nicknameRestoreStarted) return;
    nicknameRestoreStarted = true;
    let stored = "";
    try {
      stored = localStorage.getItem(nicknameStorageKey) || "";
    } catch {
      setNicknameStorageReady(true);
      return;
    }
    if (!stored || stored === state().nickname) {
      setNicknameStorageReady(true);
      return;
    }
    void runAction(() => Backend.SetNickname(stored)).then((restored) => {
      if (!restored) {
        try { localStorage.removeItem(nicknameStorageKey); } catch { /* storage unavailable */ }
      }
      setNicknameStorageReady(true);
    });
  });
  createEffect(() => {
    if (!nicknameStorageReady()) return;
    const nickname = state().nickname;
    try {
      if (nickname) localStorage.setItem(nicknameStorageKey, nickname);
      else localStorage.removeItem(nicknameStorageKey);
    } catch { /* storage unavailable */ }
  });
  createEffect(() => {
    if (!ready() || !nicknameStorageReady() || busy() || pushToTalkRestoreStarted) return;
    pushToTalkRestoreStarted = true;
    const preference = pushToTalk();
    void runAction(
      () => Backend.ConfigurePushToTalk(preference.enabled, preference.code),
      { type: "audio", title: "按键说话设置失败" },
    ).then((restored) => {
      if (!restored) {
        // A temporary backend failure must not discard the user's chosen key.
        const disabled = { enabled: false, code: preference.code };
        setPushToTalk(disabled);
        writePushToTalkPreference(disabled);
      }
    });
  });
  createEffect(() => {
    if (!ready() || !nicknameStorageReady() || busy() || audioPreferencesRestoreStarted) return;
    audioPreferencesRestoreStarted = true;
    let echoCancellation = true;
    let noiseSuppression = true;
    let remoteLoudnessNormalization = true;
    try {
      echoCancellation = localStorage.getItem(echoCancellationDisabledStorageKey) !== "1";
      noiseSuppression = localStorage.getItem(noiseSuppressionDisabledStorageKey) !== "1";
      remoteLoudnessNormalization = localStorage.getItem(remoteLoudnessNormalizationDisabledStorageKey) !== "1";
    } catch {
      setAudioPreferencesStorageReady(true);
      return;
    }
    const restoreEchoCancellation = echoCancellation !== state().audio.echoCancellation;
    const restoreNoiseSuppression = noiseSuppression !== state().audio.noiseSuppression;
    const restoreRemoteLoudnessNormalization = remoteLoudnessNormalization !== state().audio.remoteLoudnessNormalization;
    if (!restoreEchoCancellation && !restoreNoiseSuppression && !restoreRemoteLoudnessNormalization) {
      setAudioPreferencesStorageReady(true);
      return;
    }
    void runAction(async () => {
      if (restoreEchoCancellation) await Backend.SetEchoCancellation(echoCancellation);
      if (restoreNoiseSuppression) await Backend.SetNoiseSuppression(noiseSuppression);
      if (restoreRemoteLoudnessNormalization) await Backend.SetRemoteLoudnessNormalization(remoteLoudnessNormalization);
    }, { type: "audio", title: "音频设置恢复失败" }).then((restored) => {
      if (restored) setAudioPreferencesStorageReady(true);
      else audioPreferencesRestoreStarted = false;
    });
  });
  createEffect(() => {
    if (!audioPreferencesStorageReady()) return;
    try {
      if (state().audio.echoCancellation) localStorage.removeItem(echoCancellationDisabledStorageKey);
      else localStorage.setItem(echoCancellationDisabledStorageKey, "1");
      if (state().audio.noiseSuppression) localStorage.removeItem(noiseSuppressionDisabledStorageKey);
      else localStorage.setItem(noiseSuppressionDisabledStorageKey, "1");
      if (state().audio.remoteLoudnessNormalization) localStorage.removeItem(remoteLoudnessNormalizationDisabledStorageKey);
      else localStorage.setItem(remoteLoudnessNormalizationDisabledStorageKey, "1");
    } catch { /* storage unavailable */ }
  });

  async function configurePushToTalk(enabled: boolean, code: string) {
    const next = { enabled, code };
    if (!await runAction(
      () => Backend.ConfigurePushToTalk(enabled, code),
      { type: "audio", title: "按键说话设置失败" },
    )) return false;
    setPushToTalk(next);
    writePushToTalkPreference(next);
    return true;
  }

  async function runAction(action: () => Promise<void>, issue?: IssueContext) {
    if (!ready() || busy()) return false;
    setBusy(true);
    try {
      await action();
      await remote.refresh();
      return true;
    } catch (cause) {
      const message = (cause instanceof Error ? cause.message : String(cause || "未知错误"))
        .replace(/^Error:\s*/, "").trim();
      if (issue?.onError) {
        issue.onError(message);
      } else {
        reportIssue({
          type: issue?.type ?? "general",
          title: issue?.title,
          message,
        });
      }
      return false;
    } finally {
      setBusy(false);
    }
  }

  function openSettings() {
    closeOpenPopovers();
    setSettingsOpen(true);
  }

  function toggleWindowMaximised() {
    windowStateGeneration++;
    setWindowMaximised((maximised) => !maximised);
    WindowToggleMaximise();
  }

  function closeSettings() {
    setSettingsOpen(false);
    queueMicrotask(() => settingsButton?.focus({ preventScroll: true }));
  }

  async function copyInvite() {
    const copied = await runAction(async () => {
      const invite = await Backend.GetInvite();
      if (!invite) throw new Error("当前没有房间邀请");
      if (!await ClipboardSetText(invite)) throw new Error("无法写入系统剪贴板");
    }, { type: "room", title: "复制房间邀请失败" });
    if (!copied) return;
    setInviteCopied(true);
    window.clearTimeout(copyTimer);
    copyTimer = window.setTimeout(() => setInviteCopied(false), 1600);
  }

  function updateRoomHistory(history: RoomHistoryEntry[]) {
    setRoomHistory(history);
    try {
      if (history.length > 0) localStorage.setItem(roomHistoryStorageKey, JSON.stringify(history));
      else localStorage.removeItem(roomHistoryStorageKey);
    } catch { /* storage unavailable */ }
  }

  return (
    <main class="shell" classList={{ maximised: customWindowControls && windowMaximised() }}>
      <header
        class="topbar"
        onDblClick={(event) => {
          if (customWindowControls && event.target instanceof Element && !event.target.closest("button")) toggleWindowMaximised();
        }}
      >
        <div class="topbar-leading">
          <Show when={inRoom()}>
            <button
              class="topbar-icon-button back-button"
              type="button"
              disabled={busy() || !ready()}
              aria-label={t("离开房间")}
              title={t("离开房间")}
              onClick={() => void leaveRoomAction?.()}
            ><BackIcon /></button>
          </Show>
          <div class="wordmark">
            BORK<span>/</span>
            <span classList={{ "room-name": inRoom() }}>
              {state().room?.name || "VOICE"}
            </span>
            <Show when={inRoom()}>
              <button
                class="topbar-icon-button copy-invite-button"
                classList={{ copied: inviteCopied() }}
                type="button"
                disabled={busy() || !ready()}
                aria-label={t(inviteCopied() ? "邀请已复制" : "复制房间邀请")}
                title={t(inviteCopied() ? "邀请已复制" : "复制房间邀请")}
                onClick={() => void copyInvite()}
              >
                <Show when={inviteCopied()} fallback={<CopyIcon />}><CheckIcon /></Show>
              </button>
            </Show>
          </div>
        </div>
        <div class="topbar-actions">
          <Show when={attentionItems().length > 0}>
            <div
              class="attention-center"
              classList={{ "is-open": attentionOpen() }}
              onFocusOut={(event) => {
                if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setAttentionOpen(false);
              }}
              onKeyDown={(event) => {
                if (event.key !== "Escape") return;
                event.preventDefault();
                setAttentionOpen(false);
                attentionButton?.focus();
              }}
            >
              <button
                ref={attentionButton}
                class="topbar-icon-button attention-button"
                classList={{ "has-error": attentionItems().some((item) => item.level === "error") }}
                type="button"
                aria-label={t("查看 {count} 条需要关注的信息", { count: attentionItems().length })}
                aria-controls="attention-popover"
                aria-describedby="attention-popover"
                aria-expanded={attentionOpen()}
                title={t("警告和错误")}
                onClick={() => setAttentionOpen((open) => !open)}
              >
                <WarningIcon />
              </button>
              <section id="attention-popover" class="attention-popover" aria-label={t("需要关注的信息")}>
                <header><strong>{t("需要关注")}</strong><span>{attentionItems().length}</span></header>
                <ul>
                  <Index each={attentionItems()}>{(item) => (
                    <li class="attention-item" classList={{ [item().level]: true }}>
                      <div>
                        <strong>{item().title}</strong>
                        <p>{item().message}</p>
                      </div>
                      <Show when={item().id}>{(id) => (
                        <button
                          type="button"
                          aria-label={t("关闭：{title}", { title: item().title })}
                          onClick={() => {
                            dismissIssue(id());
                            queueMicrotask(() => {
                              const target = attentionButton?.isConnected ? attentionButton : settingsButton;
                              target?.focus({ preventScroll: true });
                            });
                          }}
                        ><CloseIcon /></button>
                      )}</Show>
                    </li>
                  )}</Index>
                </ul>
              </section>
            </div>
          </Show>
          <button ref={settingsButton} class="topbar-icon-button settings-button" type="button" disabled={!ready()} aria-label={t("打开设置")} title={t("设置")} onClick={openSettings}>
            <SettingsIcon />
          </button>
          <Show when={customWindowControls}>
            <div class="window-controls" role="group" aria-label={t("窗口控制")}>
              <button class="window-control-button" type="button" aria-label={t("最小化窗口")} title={t("最小化")} onClick={WindowMinimise}><MinimiseIcon /></button>
              <button
                class="window-control-button"
                type="button"
                aria-label={t(windowMaximised() ? "还原窗口" : "最大化窗口")}
                title={t(windowMaximised() ? "还原" : "最大化")}
                onClick={toggleWindowMaximised}
              >
                <Show when={windowMaximised()} fallback={<MaximiseIcon />}><RestoreIcon /></Show>
              </button>
              <button class="window-control-button close" type="button" aria-label={t("关闭窗口")} title={t("关闭")} onClick={Quit}><CloseIcon /></button>
            </div>
          </Show>
        </div>
        <span class="visually-hidden" role="status" aria-live="polite">{inviteCopied() ? t("房间邀请已复制") : ""}</span>
        <span class="visually-hidden" role="alert">{translateMessage(lastAnnouncement())}</span>
      </header>

      <section ref={mainView} class="main-view" tabindex="-1">
        <Show
          when={inRoom()}
          fallback={
            <Lobby
              busy={busy()}
              ready={ready()}
              history={roomHistory()}
              runAction={runAction}
              removeHistory={(invite) => updateRoomHistory(roomHistory().filter((entry) => entry.invite !== invite))}
            />
          }
        >
          <Room
            state={state()}
            friendly={friendly()}
            screenFullscreen={screenFullscreen()}
            busy={busy()}
            ready={ready()}
            runAction={runAction}
            pushToTalk={pushToTalk()}
            configurePushToTalk={configurePushToTalk}
            reportIssue={reportIssue}
            registerLeaveAction={(action) => { leaveRoomAction = action; }}
            toggleScreenFullscreen={toggleScreenFullscreen}
            exitScreenFullscreen={exitScreenFullscreen}
          />
        </Show>
      </section>

      <Show when={settingsOpen()}>
        <Settings
          state={state()}
          busy={busy()}
          ready={ready()}
          close={closeSettings}
          runAction={runAction}
          pushToTalk={pushToTalk()}
          configurePushToTalk={configurePushToTalk}
          issue={reportedIssues()[0]}
          dismissIssue={dismissIssue}
        />
      </Show>

    </main>
  );
}

function BackIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m12.25 5-7 7 7 7M5.75 12h13" /></svg>;
}

function CopyIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="8.5" y="8.5" width="11" height="11" rx="2" /><path d="M16.5 8.5v-2a2 2 0 0 0-2-2h-8a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" /></svg>;
}

function CheckIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7.5" /></svg>;
}

function SettingsIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h10M18 7h2M4 17h2M10 17h10M14 4v6M6 14v6" /></svg>;
}

function WarningIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 4.5 20 19H4zM12 9v4.5M12 16.5h.01" /></svg>;
}

function MinimiseIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 17h12" /></svg>;
}

function MaximiseIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="6.5" y="6.5" width="11" height="11" rx="1" /></svg>;
}

function RestoreIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M8 8V6.5h9.5V16H16M6.5 8H16v9.5H6.5z" /></svg>;
}

function CloseIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m7 7 10 10M17 7 7 17" /></svg>;
}

interface LobbyProps extends ActionProps {
  history: readonly RoomHistoryEntry[];
  removeHistory: (invite: string) => void;
}

type LobbyPage = "home" | "create" | "join";

function Lobby(props: LobbyProps) {
  const [roomName, setRoomName] = createSignal("");
  const [invite, setInvite] = createSignal("");
  const [page, setPage] = createSignal<LobbyPage>("home");
  let createButton: HTMLButtonElement | undefined;
  let joinButton: HTMLButtonElement | undefined;
  let roomNameInput: HTMLInputElement | undefined;
  let inviteInput: HTMLTextAreaElement | undefined;

  function openPage(next: Exclude<LobbyPage, "home">) {
    setPage(next);
    queueMicrotask(() => (next === "create" ? roomNameInput : inviteInput)?.focus({ preventScroll: true }));
  }

  function returnHome() {
    const previous = page();
    if (previous === "home" || props.busy) return;
    setPage("home");
    queueMicrotask(() => (previous === "create" ? createButton : joinButton)?.focus({ preventScroll: true }));
  }

  function handleLobbyKeyDown(event: KeyboardEvent) {
    if (event.key !== "Escape" || page() === "home" || props.busy) return;
    event.preventDefault();
    event.stopPropagation();
    returnHome();
  }

  async function createRoom(event: SubmitEvent) {
    event.preventDefault();
    if (await props.runAction(
      () => Backend.CreateRoom(roomName().trim()),
      { type: "room", title: "创建房间失败" },
    )) setRoomName("");
  }

  async function joinRoom(event: SubmitEvent) {
    event.preventDefault();
    if (await props.runAction(
      () => Backend.JoinRoom(invite().trim()),
      { type: "room", title: "加入房间失败" },
    )) setInvite("");
  }

  return (
    <section class="lobby-view" classList={{ "subview-open": page() !== "home" }} onKeyDown={handleLobbyKeyDown}>
      <Show when={page() === "home"} fallback={
        <section class="lobby-subview" aria-labelledby="lobbySubviewTitle">
          <header class="lobby-subview-header">
            <button class="lobby-subview-back" type="button" disabled={props.busy} aria-label={t("返回")} title={t("返回")} onClick={returnHome}>
              <BackIcon />
            </button>
            <h1 id="lobbySubviewTitle">{t(page() === "create" ? "创建房间" : "加入房间")}</h1>
          </header>
          <Show when={page() === "create"} fallback={
            <form class="lobby-form join" onSubmit={joinRoom}>
              <textarea
                ref={inviteInput}
                id="inviteInput"
                aria-label={t("房间邀请")}
                aria-describedby="inviteInputDescription"
                maxlength={maxInviteLength}
                spellcheck={false}
                autocomplete="off"
                placeholder={t("粘贴房间成员发送的邀请链接")}
                value={invite()}
                onInput={(event) => setInvite(event.currentTarget.value)}
                required
              />
              <p id="inviteInputDescription" class="lobby-input-description">{t("链接格式：")}<code>bork://join/…</code></p>
              <button class="lobby-submit" type="submit" disabled={props.busy || !props.ready} aria-label={t("加入房间")}>
                <span>{t("进入")}</span>
                <ChevronIcon />
              </button>
            </form>
          }>
            <form class="lobby-form" onSubmit={createRoom}>
              <input
                ref={roomNameInput}
                id="roomName"
                aria-label={t("房间名称")}
                autocomplete="off"
                placeholder={t("输入房间名称")}
                value={roomName()}
                onInput={(event) => setRoomName(event.currentTarget.value)}
                required
              />
              <button class="lobby-submit" type="submit" disabled={props.busy || !props.ready} aria-label={t("创建并进入房间")}>
                <span>{t("进入")}</span>
                <ChevronIcon />
              </button>
            </form>
          </Show>
        </section>
      }>
        <section class="lobby-panel" aria-label={t("房间操作")}>
          <div class="lobby-entry-actions">
            <button
              ref={createButton}
              class="lobby-entry-button create"
              type="button"
              disabled={props.busy || !props.ready}
              onClick={() => openPage("create")}
            >
              <CreateRoomIcon />
              <span>{t("创建房间")}</span>
              <ChevronIcon />
            </button>
            <button
              ref={joinButton}
              class="lobby-entry-button"
              type="button"
              disabled={props.busy || !props.ready}
              onClick={() => openPage("join")}
            >
              <JoinRoomIcon />
              <span>{t("加入房间")}</span>
              <ChevronIcon />
            </button>
          </div>
          <Show when={props.history.length > 0}>
            <section class="room-history" aria-labelledby="roomHistoryLabel">
              <div id="roomHistoryLabel" class="room-history-label">{t("最近房间")}</div>
              <ul class="room-history-list">
                <For each={props.history}>{(room) => (
                  <li class="room-history-item">
                    <button
                      class="room-history-tag"
                      type="button"
                      disabled={props.busy || !props.ready}
                      title={t("重新加入 {name} · {time}", { name: room.name, time: new Date(room.visitedAt).toLocaleString(locale()) })}
                      onClick={() => void props.runAction(
                        () => Backend.JoinRoom(room.invite),
                        { type: "room", title: "重新加入房间失败" },
                      )}
                    >
                      <HistoryIcon />
                      <span>{room.name}</span>
                    </button>
                    <button
                      class="room-history-remove"
                      type="button"
                      aria-label={t("从最近房间移除 {name}", { name: room.name })}
                      title={t("移除记录")}
                      onClick={() => props.removeHistory(room.invite)}
                    ><CloseIcon /></button>
                  </li>
                )}</For>
              </ul>
            </section>
          </Show>
        </section>
      </Show>
    </section>
  );
}

function CreateRoomIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg>;
}

function JoinRoomIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M14 5h5v14h-5M5 12h10M11 8l4 4-4 4" /></svg>;
}

function ChevronIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6" /></svg>;
}

function HistoryIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4.5 12a7.5 7.5 0 1 0 2.2-5.3L4.5 9M4.5 4.5V9H9M12 8v4.5l3 1.8" /></svg>;
}

function readPushToTalkPreference(): PushToTalkPreference {
  try {
    return {
      enabled: localStorage.getItem(pushToTalkEnabledStorageKey) === "1",
      code: localStorage.getItem(pushToTalkKeyStorageKey) || defaultPushToTalkKey,
    };
  } catch {
    return { enabled: false, code: defaultPushToTalkKey };
  }
}

function writePushToTalkPreference(preference: PushToTalkPreference) {
  try {
    if (preference.enabled) localStorage.setItem(pushToTalkEnabledStorageKey, "1");
    else localStorage.removeItem(pushToTalkEnabledStorageKey);
    localStorage.setItem(pushToTalkKeyStorageKey, preference.code);
  } catch { /* storage unavailable */ }
}

function readRoomHistory() {
  try {
    return parseRoomHistory(localStorage.getItem(roomHistoryStorageKey));
  } catch {
    return [];
  }
}
