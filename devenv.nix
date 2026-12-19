{ pkgs, ... }:

let
  developmentEnvironment = import ./nix/development-environment.nix { inherit pkgs; };
in
{
  # Keep the default stdenv out of the shell. Buck2 links with the host's
  # C compiler.
  stdenv = pkgs.stdenvNoCC;

  packages = developmentEnvironment.packages;
  env = developmentEnvironment.env;
  enterShell = developmentEnvironment.enterShell;
}
