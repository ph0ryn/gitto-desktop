{
  description = "gitto — A read-only local Git repository viewer";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  inputs.crane.url = "github:ipetkov/crane";

  outputs =
    {
      self,
      nixpkgs,
      crane,
    }:
    let
      inherit (nixpkgs) lib;

      manifest = builtins.fromTOML (builtins.readFile ./Cargo.toml);
      version = manifest.workspace.package.version;
      runeRev = manifest.workspace.dependencies.rune.rev;

      # x86_64-darwin は nixpkgs 26.11 で打ち切られており対象外とする。
      systems = [
        "aarch64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];

      eachSystem =
        f:
        lib.genAttrs systems (
          system:
          let
            pkgs = nixpkgs.legacyPackages.${system};
          in
          # Rune の rust-toolchain.toml は 1.99.1 を要求する。nixpkgs 側が
          # それより古くなったら黙って壊さず評価時に落とす。
          assert lib.versionAtLeast pkgs.rustc.version "1.99";
          f { inherit system pkgs; }
        );

      # Rune の git 依存 32 クレートはすべて同一 (url, rev)。importCargoLock は
      # outputHashes を rev 単位に畳むので、1 エントリで全クレートを覆える。
      # rev を上げたら Cargo.toml の rev を渡して再生成する:
      #   nix-prefetch-git --url https://github.com/anomalyco/rune --rev "$rev"
      runeHash = "sha256-8ckiCv4hKgzJGsuNVFf3OB9THxAD8AGgLk5mh2U2z9I=";

      cargoLock = {
        lockFile = ./Cargo.lock;
        outputHashes."rune-0.0.1" = runeHash;
      };

      # importCargoLock は git 依存の各クレートを `<name>-<version>` の別 store path として
      # 並べる。Rune の rune-paint/build.rs はワークスペース内の兄弟クレートを
      # `../rune-render/src/shaders/*.wgsl` の相対パスで読むため、この配置では兄弟が
      # 存在せずビルドできない（vendor したクレートの親は flat な store path）。
      # 実際の `cargo vendor` は git 依存を `<name>` で並べるので、同じ形に付け替える。
      # git 依存かどうかは importCargoLock が各クレートに置く `.cargo-config` で判定する。
      mkCargoVendorDir =
        pkgs:
        let
          vendor = pkgs.rustPlatform.importCargoLock cargoLock;
        in
        pkgs.runCommand "cargo-vendor-dir" { } ''
          mkdir -p $out
          substitute ${vendor}/.cargo/config.toml "$out/config.toml" \
            --replace-fail 'directory = "cargo-vendor-dir"' "directory = \"$out\""
          for crate in ${vendor}/*; do
            [ -d "$crate" ] || continue
            name=$(basename "$crate")
            if [ -e "$crate/.cargo-config" ]; then
              name=''${name%-*}
              # build.rs の作業ディレクトリから .. が vendor 内を指すようにする。
              cp -rL "$crate" "$out/$name"
            else
              ln -s "$crate" "$out/$name"
            fi
          done
        '';

      # Linux で dlopen される実行時ライブラリ。ビルド時のヘッダは要らないが、
      # RUNPATH では解決されないので LD_LIBRARY_PATH で渡す。
      linuxRuntimeLibs =
        pkgs: with pkgs; [
          fontconfig
          libxkbcommon
          vulkan-loader
          wayland
        ];

      cargoArgs = pkgs: {
        pname = "gitto";
        inherit version;
        src = self;
        cargoVendorDir = mkCargoVendorDir pkgs;
        cargoExtraArgs = "--locked --workspace";
        nativeBuildInputs = [ pkgs.pkg-config ];
        strictDeps = true;
      };

      mkGitto =
        pkgs:
        let
          craneLib = crane.mkLib pkgs;
          args = (cargoArgs pkgs) // {
            doCheck = false;
          };
        in
        assert lib.versionAtLeast pkgs.rustc.version "1.99";
        craneLib.buildPackage (
          args
          // {
            cargoArtifacts = craneLib.buildDepsOnly (
              args
              // {
                buildPhaseCargoCommand = "cargoWithProfile build ${args.cargoExtraArgs}";
              }
            );
            nativeBuildInputs =
              args.nativeBuildInputs ++ lib.optional pkgs.stdenv.hostPlatform.isLinux pkgs.makeWrapper;
            postInstall =
              lib.optionalString pkgs.stdenv.hostPlatform.isDarwin ''
                app_dir="$out/Applications/gitto.app"
                mkdir -p "$app_dir/Contents/MacOS" "$app_dir/Contents/Resources"
                mv "$out/bin/gitto-desktop" "$app_dir/Contents/MacOS/gitto-desktop"
                mv "$out/bin/gitto" "$app_dir/Contents/MacOS/gitto"
                substitute packaging/macos/Info.plist.in "$app_dir/Contents/Info.plist" \
                  --replace-fail "@VERSION@" "${version}"
                ln -s ../Applications/gitto.app/Contents/MacOS/gitto "$out/bin/gitto"
              ''
              + lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
                install -Dm644 packaging/linux/dev.gitto.gitto.desktop \
                  "$out/share/applications/dev.gitto.gitto.desktop"
              '';
            postFixup = lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
              wrapProgram $out/bin/gitto-desktop \
                --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath (linuxRuntimeLibs pkgs)}
            '';
            passthru.runeRev = runeRev;
            meta = {
              description = "A read-only local git repository viewer";
              mainProgram = "gitto";
              platforms = systems;
            };
          }
        );
    in
    {
      overlays.default = final: _prev: {
        gitto = mkGitto final;
      };

      homeManagerModules = {
        gitto-desktop = import ./nix/home-manager-module.nix self;
        default = self.homeManagerModules.gitto-desktop;
      };

      packages = eachSystem (
        { pkgs, ... }:
        let
          gitto = mkGitto pkgs;
        in
        {
          inherit gitto;
          default = gitto;
        }
      );

      apps = eachSystem (
        { system, ... }:
        let
          pkg = self.packages.${system}.default;
          gitto = {
            type = "app";
            program = "${pkg}/bin/gitto";
            meta.description = "gitto launcher";
          };
        in
        {
          default = gitto;
          inherit gitto;
        }
      );

      checks = eachSystem (
        { pkgs, ... }:
        let
          craneLib = crane.mkLib pkgs;
          args = (cargoArgs pkgs) // {
            CARGO_PROFILE = "dev";
          };
          checkArgs = args // {
            cargoArtifacts = craneLib.buildDepsOnly (
              args
              // {
                buildPhaseCargoCommand = "cargoWithProfile check ${args.cargoExtraArgs} --all-targets";
              }
            );
            doInstallCargoArtifacts = false;
          };
        in
        {
          fmt = craneLib.cargoFmt (args // { cargoExtraArgs = "--all"; });
          clippy = craneLib.cargoClippy (
            checkArgs
            // {
              cargoClippyExtraArgs = "--all-targets -- -D warnings";
            }
          );
          test = craneLib.cargoTest (
            checkArgs
            // {
              nativeBuildInputs = args.nativeBuildInputs ++ [ pkgs.git ];
            }
          );
          home-manager-module =
            let
              hmStub = {
                options = {
                  home.packages = lib.mkOption {
                    type = lib.types.listOf lib.types.package;
                    default = [ ];
                  };
                  xdg.configFile = lib.mkOption {
                    type = lib.types.attrsOf (
                      lib.types.submodule {
                        options.source = lib.mkOption {
                          type = lib.types.path;
                        };
                      }
                    );
                    default = { };
                  };
                };
              };
              evalModule =
                moduleConfig:
                (lib.evalModules {
                  specialArgs = {
                    inherit pkgs;
                  };
                  modules = [
                    hmStub
                    self.homeManagerModules.default
                    moduleConfig
                  ];
                }).config;
              disabled = evalModule {
                programs.gitto-desktop.enable = false;
              };
              emptySettings = evalModule {
                programs.gitto-desktop = {
                  enable = true;
                  package = null;
                };
              };
              withSettings = evalModule {
                programs.gitto-desktop = {
                  enable = true;
                  package = null;
                  settings = {
                    appearance = {
                      theme = "dark";
                      light_transparency = "none";
                      dark_transparency = "max";
                    };
                    code = {
                      font_size = 14.0;
                      line_height = 1.6;
                      wrap = true;
                      colors = "follow_theme";
                    };
                    diff = {
                      layout = "split";
                    };
                  };
                };
              };
              generated = withSettings.xdg.configFile."gitto-desktop.toml".source;
            in
            assert disabled.home.packages == [ ];
            assert disabled.xdg.configFile == { };
            assert emptySettings.xdg.configFile == { };
            pkgs.runCommand "check-home-manager-module" { } ''
              grep -q '^\[appearance\]$' "${generated}"
              grep -q '^theme = "dark"$' "${generated}"
              grep -q '^light_transparency = "none"$' "${generated}"
              grep -q '^dark_transparency = "max"$' "${generated}"
              grep -q '^\[code\]$' "${generated}"
              grep -q '^font_size = 14\.0$' "${generated}"
              grep -q '^line_height = 1\.6$' "${generated}"
              grep -q '^wrap = true$' "${generated}"
              grep -q '^colors = "follow_theme"$' "${generated}"
              grep -q '^\[diff\]$' "${generated}"
              grep -q '^layout = "split"$' "${generated}"
              touch "$out"
            '';
        }
      );

      devShells = eachSystem (
        { pkgs, ... }:
        let
          isLinux = pkgs.stdenv.hostPlatform.isLinux;
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              git
              pkg-config
            ];
            buildInputs = lib.optionals isLinux (linuxRuntimeLibs pkgs);
            shellHook = lib.optionalString isLinux ''
              export LD_LIBRARY_PATH="${lib.makeLibraryPath (linuxRuntimeLibs pkgs)}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
            '';
          };
        }
      );

      # nixfmt-rfc-style は nixpkgs で nixfmt の別名になり非推奨の警告が出る。
      formatter = eachSystem ({ pkgs, ... }: pkgs.nixfmt);
    };
}
