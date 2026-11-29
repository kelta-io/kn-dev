//! uniffi's binding generator at the workspace's pinned uniffi (kn-dev spec p8/02 R4): `kn-apple/
//! scripts/build-core.sh` runs it in library mode on the built library, so the Swift bindings and
//! the framework come from the same build. Built only with the `bindgen` feature.

fn main() {
    uniffi::uniffi_bindgen_main();
}
