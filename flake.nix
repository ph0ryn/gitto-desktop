{
  description = "gitto — ローカル Git リポジトリを読むデスクトップアプリ";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;

      # 版と Rune の rev は Cargo.toml / Cargo.lock が正本。flake に複製しない。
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
          cp -L ${vendor}/Cargo.lock $out/Cargo.lock
          cp -rL ${vendor}/.cargo $out/.cargo
          for crate in ${vendor}/*; do
            [ -d "$crate" ] || continue
            name=$(basename "$crate")
            if [ -e "$crate/.cargo-config" ]; then
              # git 依存の `<name>-<version>` から version を落とす
              name=''${name%-*}
            fi
            ln -s "$crate" "$out/$name"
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

      # GUI とランチャーは互いをリンクしない別クレートなので、1 回のビルドで
      # 両方が $out/bin に入る（install の既定動作）。
      mkGitto =
        pkgs:
        assert lib.versionAtLeast pkgs.rustc.version "1.99";
        pkgs.rustPlatform.buildRustPackage {
          pname = "gitto";
          inherit version;
          src = self;
          cargoDeps = mkCargoVendorDir pkgs;
          # README のソースビルドと同じ Cargo コマンド。
          cargoBuildFlags = [
            "--locked"
            "--workspace"
          ];
          doCheck = false; # 整形・静的解析・テストは checks.* に一本化する
          nativeBuildInputs = [
            pkgs.pkg-config
          ]
          ++ lib.optional pkgs.stdenv.hostPlatform.isLinux pkgs.makeWrapper;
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
        };
    in
    {
      overlays.default = final: _prev: {
        gitto = mkGitto final;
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

      # CI はこの 3 つを nix flake check 経由でしか呼ばない（development.md）。
      # vendor ディレクトリ（cargoDeps）は 3 つで共有し、フェッチは 1 回で済む。
      checks = eachSystem (
        { pkgs, ... }:
        let
          cargoEnv = {
            src = self;
            cargoDeps = mkCargoVendorDir pkgs;
            nativeBuildInputs = with pkgs; [
              cargo
              rustc
              clippy
              rustfmt
              git # gitto-core のテストは一時リポジトリを作る
              pkg-config
              pkgs.rustPlatform.cargoSetupHook
            ];
            strictDeps = true;
          };
          mkCheck =
            name: command:
            pkgs.stdenv.mkDerivation (
              {
                pname = "gitto-${name}";
                inherit version;
                buildPhase = ''
                  runHook preBuild
                  ${command}
                  runHook postBuild
                '';
                installPhase = ''
                  mkdir -p $out
                  touch $out/passed
                '';
              }
              // cargoEnv
            );
        in
        {
          fmt = mkCheck "fmt" "cargo fmt --all -- --check";
          clippy = mkCheck "clippy" "cargo clippy --workspace --all-targets --locked -- -D warnings";
          test = mkCheck "test" "cargo test --workspace --locked";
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
            # dlopen は LD_LIBRARY_PATH を見る。buildInputs 任せにせず明示する。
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
