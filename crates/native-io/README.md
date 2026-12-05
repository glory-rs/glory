# glory-native-io

Engine-independent native operating-system capability drivers (`permissions`, `clipboard`, and `files`) shared across Glory's native hosts (`glory-apace` and `glory-wry`).

All capabilities are opt-in via explicit Cargo features (`permissions`, `clipboard`, `files`), enforce finite byte/read/concurrency budgets, and never invoke application UI closures from worker or JNI callbacks.
