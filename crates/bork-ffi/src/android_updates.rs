//! Android 直装包的安装接口。文件描述符只交给本机的包安装器，不进入业务快照或 Swift 绑定。
use bork_update::{Target, Updater};
use jni::{
    EnvUnowned,
    errors::{Error, ThrowRuntimeExAndDefault},
    jni_mangle,
    objects::{JClass, JString},
};
use std::{os::fd::IntoRawFd, sync::OnceLock};

static UPDATER: OnceLock<Option<Updater>> = OnceLock::new();

#[jni_mangle("moe.iii.bork.DirectUpdates")]
pub fn update_state<'caller>(
    mut unowned: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    directory: JString<'caller>,
    action: JString<'caller>,
) -> JString<'caller> {
    unowned
        .with_env(|env| {
            let updater = UPDATER.get_or_init(|| {
                if option_env!("BORK_ANDROID_DIRECT") != Some("1") {
                    return None;
                }
                Updater::new_in(Target::Android, || {}, directory.to_string().into())
            });
            let Some(updater) = updater else {
                return Ok(JString::null());
            };
            match action.to_string().as_str() {
                "resume" => updater.check_if_due(),
                "check" => updater.check(),
                "download" => updater.download(),
                _ => {}
            }
            JString::from_str(env, serde_json::to_string(&updater.state()).unwrap())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("moe.iii.bork.DirectUpdates")]
pub fn take_apk<'caller>(mut unowned: EnvUnowned<'caller>, _class: JClass<'caller>) -> i32 {
    unowned
        .with_env(|_| -> Result<_, Error> {
            let Some(apk) = UPDATER
                .get()
                .and_then(Option::as_ref)
                .and_then(Updater::take_verified)
            else {
                return Ok(-1);
            };
            // Kotlin 通过 adoptFd 接管同一个已校验的匿名文件。
            Ok(apk.into_raw_fd())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
