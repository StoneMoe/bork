//! Android 直装包的安装接口。文件描述符只交给本机的包安装器，不进入业务快照或 Swift 绑定。
use super::{UPDATER, Updater};
use jni::{
    EnvUnowned,
    errors::{Error, ThrowRuntimeExAndDefault},
    jni_mangle,
    objects::JClass,
};
use std::os::fd::IntoRawFd;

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
