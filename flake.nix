{
  description = "obs-spotify-now-playing development environment";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { nixpkgs, rust-overlay, ... }:
    let
      # The hosts of toolchains/rust_release.bzl that Nix supports.
      systems = [
        "aarch64-darwin"
        "x86_64-linux"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      pkgsFor =
        system:
        import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        };
    in
    {
      devShells = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
          developmentEnvironment = import ./nix/development-environment.nix { inherit pkgs; };
        in
        {
          default = pkgs.mkShellNoCC (
            developmentEnvironment.env
            // {
              packages = developmentEnvironment.packages;
              shellHook = developmentEnvironment.enterShell;
            }
          );
        }
      );
    };
}
