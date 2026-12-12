{
  description = "gitto desktop development environment";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs = { nixpkgs, ... }: {
    devShells = nixpkgs.lib.genAttrs [ "aarch64-darwin" "aarch64-linux" "x86_64-linux" ] (system:
      let
        pkgs = nixpkgs.legacyPackages.${system};
      in {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            rustfmt
            clippy
            git
            pkg-config
          ];
          buildInputs = with pkgs; lib.optionals stdenv.hostPlatform.isLinux [
            libxkbcommon
            wayland
          ];
        };
      });
  };
}
