//! Safe JNI connection to an app-owned protocol-v1 FilesLedger Host.
use jni::objects::{Global, JByteArray, JLongArray, JObject, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};
pub use mobile::Stats as AndroidFileStats;

use super::*;
use crate::mobile::Client;

struct Inner {
    vm: JavaVM,
    host: Global<JObject<'static>>,
}
/// Clone one driver/service to share monotonic request IDs. A Host may be
/// claimed once; it must belong to a live Activity session in the native host.
#[derive(Clone)]
pub struct AndroidFiles(Arc<Client<Inner>>);
impl AndroidFiles {
    pub fn new(env: &mut Env<'_>, host: JObject<'_>) -> Result<Self, FileRejection> {
        if host.is_null() {
            return Err(FileRejection::Unavailable);
        }
        let version = env
            .call_method(&host, jni_str!("protocolVersion"), jni_sig!(() -> i64), &[])
            .and_then(|v| v.j());
        if version.is_err() {
            env.exception_clear();
        }
        if version.map_err(|_| FileRejection::Failed)? != 1 {
            return Err(FileRejection::Failed);
        }
        let claimed = env
            .call_method(&host, jni_str!("claim"), jni_sig!(() -> bool), &[])
            .and_then(|v| v.z());
        if claimed.is_err() {
            env.exception_clear();
        }
        if !claimed.map_err(|_| FileRejection::Failed)? {
            return Err(FileRejection::Busy);
        }
        Ok(Self(Client::new(Inner {
            vm: env.get_java_vm().map_err(|_| FileRejection::Failed)?,
            host: env
                .new_global_ref(host)
                .map_err(|_| FileRejection::Failed)?,
        })))
    }
    pub fn stats(&self) -> Result<AndroidFileStats, FileRejection> {
        self.0.host.call(|env, host| {
            let value = env
                .call_method(host, jni_str!("stats"), jni_sig!(() -> [i64]), &[])?
                .l()?;
            let array = JLongArray::cast_local(env, value)?;
            if array.is_null() || array.len(env)? != 8 {
                return Ok(Err(FileRejection::Failed));
            }
            let mut values = [0i64; 8];
            array.get_region(env, 0, &mut values)?;
            Ok(AndroidFileStats::decode(values))
        })?
    }
}
impl Inner {
    fn call<T>(
        &self,
        f: impl FnOnce(&mut Env<'_>, &Global<JObject<'static>>) -> jni::errors::Result<T>,
    ) -> Result<T, FileRejection> {
        self.vm
            .attach_current_thread(|env| {
                let result = f(env, &self.host);
                if result.is_err() {
                    env.exception_clear();
                }
                result
            })
            .map_err(|_| FileRejection::Failed)
    }
    fn command(&self, method: &jni::strings::JNIStr, id: i64) {
        let _ = self.call(|env, host| {
            env.call_method(host, method, jni_sig!((i64) -> ()), &[JValue::Long(id)])?;
            Ok(())
        });
    }

    fn poll(&self, method: &jni::strings::JNIStr, id: i64) -> Result<i64, FileRejection> {
        self.call(|env, host| {
            env.call_method(host, method, jni_sig!((i64) -> i64), &[JValue::Long(id)])?
                .j()
        })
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

impl mobile::Host for Inner {
    fn begin_pick(&self, id: i64, packet: &[u8]) -> Result<i64, FileRejection> {
        self.call(|env, host| {
            let bytes = env.byte_array_from_slice(packet)?;
            env.call_method(
                host,
                jni_str!("beginPick"),
                jni_sig!((i64,[i8]) -> i64),
                &[JValue::Long(id), JValue::Object(bytes.as_ref())],
            )?
            .j()
        })
    }
    fn poll_pick(&self, id: i64) -> Result<i64, FileRejection> {
        self.poll(jni_str!("pollPick"), id)
    }
    fn metadata(&self, id: i64) -> Result<Vec<u8>, FileRejection> {
        self.call(|env, host| {
            let object = env
                .call_method(
                    host,
                    jni_str!("metadata"),
                    jni_sig!((i64) -> [i8]),
                    &[JValue::Long(id)],
                )?
                .l()?;
            let bytes = JByteArray::cast_local(env, object)?;
            if bytes.is_null() || bytes.len(env)? > protocol::MAX_REPLY {
                return Ok(Err(FileRejection::Metadata));
            }
            Ok(Ok(env.convert_byte_array(&bytes)?))
        })?
    }
    fn adopt(&self, id: i64) -> Result<bool, FileRejection> {
        self.call(|env, host| {
            env.call_method(
                host,
                jni_str!("adopt"),
                jni_sig!((i64) -> bool),
                &[JValue::Long(id)],
            )?
            .z()
        })
    }
    fn cancel_pick(&self, id: i64) {
        self.command(jni_str!("cancelPick"), id);
    }
    fn begin_read(
        &self,
        id: i64,
        file: i64,
        offset: i64,
        length: i64,
    ) -> Result<i64, FileRejection> {
        self.call(|env, host| {
            env.call_method(
                host,
                jni_str!("beginRead"),
                jni_sig!((i64,i64,i64,i64) -> i64),
                &[
                    JValue::Long(id),
                    JValue::Long(file),
                    JValue::Long(offset),
                    JValue::Long(length),
                ],
            )?
            .j()
        })
    }
    fn poll_read(&self, id: i64) -> Result<i64, FileRejection> {
        self.poll(jni_str!("pollRead"), id)
    }
    fn take_read(&self, id: i64, length: usize) -> Result<Vec<u8>, FileRejection> {
        self.call(|env, host| {
            let object = env
                .call_method(
                    host,
                    jni_str!("takeRead"),
                    jni_sig!((i64) -> [i8]),
                    &[JValue::Long(id)],
                )?
                .l()?;
            let bytes = JByteArray::cast_local(env, object)?;
            if bytes.is_null() || bytes.len(env)? != length {
                return Ok(Err(FileRejection::Bytes));
            }
            Ok(Ok(env.convert_byte_array(&bytes)?))
        })?
    }
    fn cancel_read(&self, id: i64) {
        self.command(jni_str!("cancelRead"), id);
    }
    fn release(&self, file: i64) {
        self.command(jni_str!("release"), file);
    }
}

impl FilePicker for AndroidFiles {
    fn pick(&self, config: FileConfig) -> Reply<Option<Vec<SelectedFile>>> {
        mobile::pick(&self.0, config)
    }
}
