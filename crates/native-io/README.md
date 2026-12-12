# glory-native-io

Engine-independent native operating-system capability drivers (`permissions`, `clipboard`, and `files`) shared across Glory's native hosts (`glory-apace` and `glory-wry`).

All capabilities are opt-in via explicit Cargo features (`permissions`, `clipboard`, `files`), enforce finite byte/read/concurrency budgets, and never invoke application UI closures from worker or JNI callbacks.

## Mobile clipboard and files

Android and iOS use the same Rust jobs for clipboard transfers, file selection
and chunk reads. Each driver shares a request sequence across its clones.
The client serializes ID allocation and submission, then releases the lock
before polling. Only pending jobs wait on an 8 ms timer.

Dropping a pending job withdraws its reply. The platform retains the permit
until the underlying operation settles. A successful file selection transfers
the handles to readers, which release them on drop. Each capability keeps its
own status codes and payload checks. Android checks array bounds before JNI
copies, and the application supplies the UIKit hosts on iOS.
