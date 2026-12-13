# 開発手順

## ローカルでの作業

Flakes を有効にした Nix を使い、リポジトリのルートで作業する。Rust ツールチェーン、Rune のビルドに必要な OS 依存ライブラリ、検証用の Git は `flake.nix` の開発環境で揃える。

```sh
nix develop
```

開発シェルから、目的に応じて次のコマンドを実行する。

| 目的 | コマンド |
| --- | --- |
| ランチャー経由でカレントディレクトリを開く | `nix run .` |
| 配布用パッケージを手元で確認する | `nix build` の後に `./result/bin/gitto`（または macOS の `./result/Applications/gitto.app` / Linux の `./result/bin/gitto-desktop`） |
| 自動検査をまとめて実行する | `nix flake check` |

`nix run .` の既定の起動先は `gitto` ランチャーとする。macOS の Nix パッケージは GUI 本体とランチャーを `Applications/gitto.app` に収め、`bin/gitto` のみを PATH に公開する。新しいソースを追加したときは、Nix のビルド入力に含まれるよう Git の追跡対象に加える。

## 変更の検証

[検証基準](verification.md)から影響するケースを選び、比較や既読の規則は画面を起動せずに確かめる。実リポジトリが必要なケースは一時ディレクトリに用意する。描画、フォーカス、OS からの起動を変えたときは GUI とランチャーを実際に操作する。

依存関係を変更したら、対応するロックファイルの差分を確認し、開発シェルとパッケージの両方で確認する。

## GitHub Actions

CI は変更に対して `nix flake check` と `nix build` を実行する。整形、静的解析、テストは flake のチェックにまとめ、ローカルと CI が同じ検査を呼び出す。

ソースビルド用のジョブは Linux、macOS、Windows で Nix の外から実行する。Git、Rust と OS のビルドツールを用意し、テストと[README のソースビルド手順](../README.md#build-from-source)と同じ Cargo コマンドを使う。開発シェルが暗黙に提供する依存関係の漏れと、各 OS での互換性を検出する。

リリースも GitHub Actions で行う。配布対象ごとに同じソースをビルドし、[配布物の検証](verification.md#配布物)を通したバイナリを OS と CPU が分かる名前で GitHub Releases に添付する。公開処理は通常の CI から分け、公開権限をリリース処理に限定する。
