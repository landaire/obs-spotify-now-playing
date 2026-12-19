{ pkgs }:

let
  inherit (pkgs) lib;
  isLinux = pkgs.stdenv.hostPlatform.isLinux;

  # Cargo, for reindeer and rust-analyzer. Buck2 downloads the same release
  # itself. The rust-overlay toolchain propagates a Nix C compiler for
  # linking; only its files are taken, so the host's compiler stays the one
  # on PATH.
  rustToolchain = pkgs.buildEnv {
    name = "rust-toolchain";
    paths = [ (pkgs.rust-bin.fromRustupToolchainFile ../rust-toolchain.toml) ];
    pathsToLink = [ "/bin" "/etc" "/lib" "/libexec" "/share" ];
  };

  # One Reindeer test fails on Darwin. Elsewhere the unmodified package
  # comes from the binary cache; overriding it would rebuild it from source.
  reindeer =
    if pkgs.stdenv.hostPlatform.isDarwin then
      pkgs.reindeer.overrideAttrs { doCheck = false; }
    else
      pkgs.reindeer;
in
{
  packages = [
    rustToolchain
    reindeer
    pkgs.cargo-insta
    pkgs.curl
    pkgs.dotslash
    pkgs.python3
  ] ++ lib.optionals isLinux [ pkgs.clang ];

  # obs-sys-generate loads libclang at run time. On macOS it finds the one
  # of Xcode or the Command Line Tools.
  env = lib.optionalAttrs isLinux {
    LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
  };

  # The flake shell has no DEVENV_ROOT, so it only finds bin/buck2 when
  # entered from the repository root.
  enterShell = ''
    root="''${DEVENV_ROOT:-$PWD}"
    if [ -x "$root/bin/buck2" ]; then
      export PATH="$root/bin:$PATH"
    fi
  '';
}
