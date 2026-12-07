/** Compiler configuration only. Cargo credentials and application settings must
 * never enter the isolated fixture compiler or its children. */
export function compilerEnvironment(env) {
  return Object.fromEntries(Object.entries(env).filter(([key]) =>
    /^(?:NIX_|SDKROOT$|CC$|CXX$|AR$|PKG_CONFIG_PATH$|PKG_CONFIG_LIBDIR$|OPENSSL_DIR$|LIBCLANG_PATH$|RUSTFLAGS$|CARGO_ENCODED_RUSTFLAGS$|CARGO_PROFILE_DEV_DEBUG$|CARGO_INCREMENTAL$)/.test(key)))
}
