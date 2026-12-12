//! Explicit safe-JNI connection to the application's bounded clipboard host.
use jni::objects::{Global, JByteArray, JObject, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};

use super::*;
use crate::mobile::Client;

struct Inner {
    vm: JavaVM,
    host: Global<JObject<'static>>,
}
/// A protocol-v1 host, such as the mobile example's GloryClipboard Coordinator.
/// Java schedules actual ClipboardManager work on its main thread. The host
/// holds Activity weakly and must close on destruction; no JNI callback/export
/// or UI state crosses threads. Clone shares one host and non-wrapping IDs.
#[derive(Clone)]
pub struct AndroidClipboard(Arc<Client<Inner>>);
impl AndroidClipboard {
    pub fn new(env: &mut Env<'_>, host: JObject<'_>) -> Result<Self, ClipboardError> {
        if host.is_null() {
            return Err(ClipboardError::Unavailable);
        }
        let result = env
            .call_method(&host, jni_str!("protocolVersion"), jni_sig!(() -> i64), &[])
            .and_then(|v| v.j());
        if result.is_err() {
            env.exception_clear();
        }
        if result.map_err(|_| ClipboardError::Failed)? != 1 {
            return Err(ClipboardError::Failed);
        }
        let claimed = env
            .call_method(&host, jni_str!("claim"), jni_sig!(() -> bool), &[])
            .and_then(|v| v.z());
        if claimed.is_err() {
            env.exception_clear();
        }
        if !claimed.map_err(|_| ClipboardError::Failed)? {
            return Err(ClipboardError::Busy);
        }
        Ok(Self(Client::new(Inner {
            vm: env.get_java_vm().map_err(|_| ClipboardError::Failed)?,
            host: env
                .new_global_ref(host)
                .map_err(|_| ClipboardError::Failed)?,
        })))
    }
    /// Low 16 bits: current result records (0/1). Bit 16: physical admission.
    pub fn stats(&self) -> Result<u64, ClipboardError> {
        self.0
            .host
            .call(|env, host| {
                env.call_method(host, jni_str!("stats"), jni_sig!(() -> i64), &[])?
                    .j()
            })
            .and_then(|v| u64::try_from(v).map_err(|_| ClipboardError::Failed))
    }
}
impl Inner {
    fn call<T>(
        &self,
        f: impl FnOnce(&mut Env<'_>, &Global<JObject<'static>>) -> jni::errors::Result<T>,
    ) -> Result<T, ClipboardError> {
        self.vm
            .attach_current_thread(|env| {
                let result = f(env, &self.host);
                if result.is_err() {
                    env.exception_clear();
                }
                result
            })
            .map_err(|_| ClipboardError::Failed)
    }
}
impl mobile::Host for Inner {
    fn begin(&self, id: i64, data: Option<&[u8]>, limit: i64) -> Result<i64, ClipboardError> {
        self.call(|env, host| {
            let bytes = match data {
                Some(data) => env.byte_array_from_slice(data)?,
                None => JByteArray::null(),
            };
            env.call_method(
                host,
                jni_str!("begin"),
                jni_sig!((i64,[i8],i64) -> i64),
                &[
                    JValue::Long(id),
                    JValue::Object(bytes.as_ref()),
                    JValue::Long(limit),
                ],
            )?
            .j()
        })
    }
    fn poll(&self, id: i64) -> Result<i64, ClipboardError> {
        self.call(|env, host| {
            env.call_method(
                host,
                jni_str!("poll"),
                jni_sig!((i64) -> i64),
                &[JValue::Long(id)],
            )?
            .j()
        })
    }
    fn take(&self, id: i64, limit: usize) -> Result<Vec<u8>, ClipboardError> {
        self.call(|env, host| {
            let object = env
                .call_method(
                    host,
                    jni_str!("take"),
                    jni_sig!((i64) -> [i8]),
                    &[JValue::Long(id)],
                )?
                .l()?;
            let bytes = JByteArray::cast_local(env, object)?;
            if bytes.is_null() {
                return Ok(Err(ClipboardError::Unavailable));
            }
            if bytes.len(env)? > limit {
                return Ok(Err(ClipboardError::TooLong));
            }
            Ok(Ok(env.convert_byte_array(&bytes)?))
        })?
    }
    fn cancel(&self, id: i64) {
        let _ = self.call(|env, host| {
            env.call_method(
                host,
                jni_str!("cancel"),
                jni_sig!((i64) -> ()),
                &[JValue::Long(id)],
            )?;
            Ok(())
        });
    }
}
impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.call(|env, host| {
            env.call_method(host, jni_str!("close"), jni_sig!(() -> ()), &[])?;
            Ok(())
        });
    }
}

impl ClipboardDriver for AndroidClipboard {
    fn write(&self, text: String) -> Reply<()> {
        mobile::write(&self.0, text)
    }
    fn read(&self, limit: usize) -> Reply<String> {
        mobile::read(&self.0, limit)
    }
}
