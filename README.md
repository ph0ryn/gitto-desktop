# gitto

gitto はローカルの Git リポジトリをタブで開き、コードの全文と差分、コミット履歴を並べて読めるデスクトップアプリ。

別のリポジトリから戻ると、前回読んでいた行から続きを読める。その間に内容が変わったファイルは **Changes** で太字になる。gitto は作業ファイルやステージの状態、ブランチを変更しない。

## Install

### Nix

Flakes を有効にした Nix で起動する。

```sh
nix run github:ph0ryn/gitto-desktop
```

### Prebuilt binaries

[GitHub Releases](https://github.com/ph0ryn/gitto-desktop/releases) から OS と CPU に合う配布物を入手する。

- **macOS**: `.dmg` を開き、`gitto.app` を Applications に配置して起動する。
- **Windows**: `-setup.exe` を実行してインストールする。
- **Linux**: `.deb` をインストールする（例: `sudo apt install ./gitto-<version>-linux-x86_64.deb`）。

### Build from source

Git、Rust（Cargo を含む）、OS 用の C/C++ ビルドツールを用意する。次の例では Cargo でビルドし、生成した GUI を起動する。

```sh
git clone --depth 1 https://github.com/ph0ryn/gitto-desktop.git
cd gitto-desktop
cargo build --release --locked --workspace
./target/release/gitto-desktop
```

## Features

### Open a repository

**New Tab** で **Add Repository** を選び、ローカルのフォルダを開く。次からはリポジトリ名やパスで検索して開ける。タブを閉じても登録は残る。

### Read a change

1. **Commits** で **Working Tree** または過去のコミットを選ぶ。
2. **Changes** からファイルを選ぶと、中央にその差分が開く。太字のファイル名は差分を読むと通常の太さに戻る。チェック欄はステージ済みかどうかを示す。
3. **Diff** から **File** に切り替えると、変更箇所の前後を全文で読める。削除行からは削除前の本文を開ける。
4. **Back** で元の差分と読んでいた行に戻る。

### Explore history

- **File Tree** からファイルを開き、**Commits** をそのファイルの履歴に絞り込む。
- **Compare** でブランチやコミットを選び、変更されたファイルと差分をまとめて見る。
- **Search** で閲覧中の版を横断検索し、一致した行を全文で開く。

## Configuration

**Settings → Appearance** でタブを上部または左側に配置し、ライト・ダーク・システム追従を選べる。ペインの境界をドラッグすると幅が変わる。**Focus Mode** で本文を広げ、解除すると元の配置に戻る。

差分表示では右下に浮かぶボタンで、変更前後を縦にまとめる **Unified** と、左右に並べる **Split** を切り替えられる。

## Integrations

**Settings** からランチャー `gitto` をインストールすると、ターミナルからも開ける。

```sh
gitto .
```

現在のディレクトリを含むリポジトリが登録され、アプリで開く。すでに開いていれば、そのタブが手前に戻る。

## Documentation

- [spec.md](docs/spec.md)
- [architecture.md](docs/architecture.md)
- [verification.md](docs/verification.md)
- [development.md](docs/development.md)

## Development

リポジトリのルートで開発環境に入り、チェックを実行する。

```sh
nix develop
nix flake check
```
