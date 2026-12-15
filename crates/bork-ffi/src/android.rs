use jni::{
    EnvUnowned,
    errors::ThrowRuntimeExAndDefault,
    jni_mangle,
    objects::{JClass, JObject},
};

// 必须先在应用线程拿到 ClassLoader，网络线程才能通过系统的证书验证服务访问 HTTPS Tracker。
#[jni_mangle("moe.iii.bork.BorkApplication")]
pub fn init_verifier<'caller>(
    mut unowned: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    context: JObject<'caller>,
) {
    unowned
        .with_env(|env| rustls_platform_verifier::android::init_with_env(env, context))
        .resolve::<ThrowRuntimeExAndDefault>();
}
