# gitto

ローカルの Git リポジトリを読み取り専用で閲覧し、ファイル、変更差分、コミット履歴を並べて確認するデスクトップアプリ。

作業ツリー、ステージ済みの変更、任意のブランチ・タグ・コミットの差分をタブごとに切り替えて読める。閲覧対象の作業ファイル、index、refs には書き込まない。

## Install

### GitHub Releases

[GitHub Releases](https://github.com/ph0ryn/gitto-desktop/releases) から環境に対応するパッケージを入手する。

- **macOS (Apple Silicon)** — `.dmg` を開き、`gitto.app` を `Applications` にコピーする。
- **Linux (`x86_64` / `aarch64`)** — `.deb` をダウンロードし、`sudo apt install ./gitto-<version>-linux-<arch>.deb` で導入する。
- **Windows (`x86_64`)** — `-setup.exe` を実行してインストールする。

### Nix

Flakes を有効にした Nix 環境（`aarch64-darwin`、`x86_64-linux`、`aarch64-linux`）では、直接起動またはインストールできる。

```sh
# カレントディレクトリのリポジトリを gitto で開く
nix run github:ph0ryn/gitto-desktop

# アプリとランチャー（gitto）を導入する
nix profile install github:ph0ryn/gitto-desktop
```

NixOS / nix-darwin / Home Manager の flake からは overlay 経由で `pkgs.gitto` を導入できる。

```nix
# inputs
gitto-desktop.url = "github:ph0ryn/gitto-desktop";
gitto-desktop.inputs.nixpkgs.follows = "nixpkgs";

# module
nixpkgs.overlays = [ gitto-desktop.overlays.default ];

# home.packages など
home.packages = [ pkgs.gitto ];
```

Home Manager ではモジュール経由でパッケージと設定ファイル（`$XDG_CONFIG_HOME/gitto-desktop.toml`）をまとめて管理できる。

```nix
# inputs
gitto-desktop.url = "github:ph0ryn/gitto-desktop";
gitto-desktop.inputs.nixpkgs.follows = "nixpkgs";

# Home Manager module
imports = [ gitto-desktop.homeManagerModules.default ];

programs.gitto-desktop = {
  enable = true;
  settings = {
    appearance = {
      theme = "system";
      light_transparency = "high";
      dark_transparency = "high";
    };
    code = {
      font_size = 13.0;
      line_height = 1.5;
      wrap = false;
      colors = "follow_theme";
    };
    diff = {
      layout = "unified";
    };
  };
};
```

### Build from source

Rust 1.99.1 が必要。Linux では `pkg-config` と実行時ライブラリ（`fontconfig`、`libxkbcommon`、`vulkan-loader`、`wayland`）を用意する。

```sh
git clone https://github.com/ph0ryn/gitto-desktop.git
cd gitto-desktop
cargo build --release --locked --workspace
```

ビルドが完了すると `target/release/gitto-desktop`（GUI）と `target/release/gitto`（ランチャー）が生成される。

## Features

### Repositories and tabs

- **複数リポジトリの管理** — **Open Repository…** やフォルダのドロップからリポジトリを開き、タブで切り替える。**Repositories** から登録済みのリポジトリを検索したり、よく使うものをピン留めしてヘッダーに並べたりできる。
- **ブランチ・タグ・コミットの切り替え** — ヘッダーからローカルブランチ、タグ、コミット ID を選んで、チェックアウトせずにファイルと履歴を読む。
- **閲覧状態の復元** — 開いていたタブ、選択中のファイル、行位置、既読状態を保持し、再起動後も続きから読める。

### Browsing and comparison

- **Files と本文・差分表示** — **Files** からファイルを開き、本文表示と **Diff** 表示（**Unified** / **Split**）を切り替える。画像ファイルは変更前後を並べて表示する。
- **Changes と既読管理** — **Changes** で変更ファイル、追加・削除行数、ステージ状態を確認する。未読のファイルは太字で示され、差分を読むと既読になる。
- **Commits と Working Tree** — **Commits** から過去のコミットと現在の **Working Tree** を行き来し、選択したファイルの履歴を絞り込める。
- **Compare** — ヘッダーの **Compare** から、作業状態、index、HEAD、ブランチ、タグ、コミットの任意の組み合わせを比較する。
- **Search** — 閲覧中の版全体を対象にテキストを検索し、該当行へ移動する。
- **レイアウト調整** — 各ペインの幅調整や個別の表示切り替え、本文領域を広げる Focus Mode に対応する。

## Configuration

ヘッダー右端の **Settings** から外観や表示を変更できる。設定は `$XDG_CONFIG_HOME/gitto-desktop.toml`（未設定時は `~/.config/gitto-desktop.toml`）に TOML で保存され、ファイルを直接編集した場合も表示中の内容に即座に反映される。

- **Appearance** — **Theme**（System / Light / Dark）と、Light・Dark それぞれの **Transparency**
- **Code** — **Font size**、**Line height**、**Wrap long lines**、**Colors**
- **Diff** — **Layout**（Unified / Split）
- **Launcher** — ターミナルランチャーの導入
- **Shortcuts** — キーボードショートカットの一覧確認

## Integrations

`gitto` ランチャーを使うと、ターミナルから指定したディレクトリを含むリポジトリを GUI で開ける。

- Linux の `.deb` パッケージや `nix profile install` では `gitto` コマンドが自動で導入される。
- macOS などの Unix 環境では、アプリ内の **Settings** → **Launcher** から **Install launcher** を実行すると `~/.local/bin/gitto` が作成される（`~/.local/bin` を `PATH` に含める必要がある）。
- Windows のインストーラーでは `gitto.exe` がアプリと同じフォルダに配置される。

```sh
# 現在のディレクトリを含むリポジトリを開く
gitto
gitto .

# 指定したディレクトリを含むリポジトリを開く
gitto path/to/repo
```

アプリが停止中なら起動し、対象リポジトリのタブを前面に出す。

## Documentation

- [spec.md](docs/spec.md)
- [architecture.md](docs/architecture.md)
- [verification.md](docs/verification.md)
- [development.md](docs/development.md)

## Development

Flakes を有効にした Nix を使い、リポジトリのルートで作業する。

```sh
nix develop
```

| 目的 | コマンド |
| --- | --- |
| カレントディレクトリのリポジトリを開く | `nix run .` |
| 配布用パッケージをビルドする | `nix build`（macOS は `./result/Applications/gitto.app`、Linux は `./result/bin/gitto-desktop`） |
| 整形・静的解析・テストを一括実行する | `nix flake check` |

Nix を使わずにテストを実行する場合は `cargo test --workspace --locked` を使う。
