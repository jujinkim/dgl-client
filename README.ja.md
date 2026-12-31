# DaGaLi

[English](README.md) · [한국어](README.ko.md) · **日本語**

**Reconnect less. Resume more.**

SSH の再接続と tmux セッションへの再アタッチは DGL にお任せください。中断したところから作業を再開できます。

DaGaLi（DGL）は Android、macOS、Windows、Linux で使える GUI ベースの SSH ターミナルです。
ノートパソコンからリモートでビルドを開始し、スマートフォンで同じ tmux セッションを開いて進捗を確認できます。

**バイブ**（試験的機能）では SSH プロジェクトとデスクトップの Local フォルダを一覧できます。プロジェクトを開くと、エージェントとの会話、ツールの承認、コードの編集、専用ターミナルの起動ができます。大きな画面では、タブをドラッグして複数の会話やコードとタスクの進捗を並べて表示できます。Git の差分に行ごとにコメントを付け、分離したタスク単位で変更を適用できます。別の端末から同じホストのアカウントに接続して作業を再開できます。[設定と注意点（韓国語）](docs/VIBE.md)

バイブは同意を得てから、アプリに同梱した Rust 製ランナーをホストにインストールします。対応ホストは macOS と Linux の ARM64・x86_64、および Windows x64 です。インストール、起動時の検証、共通の CLI フックには Python 3.9 以降が必要です。ホストでのコンパイルは不要です。

上部のプロジェクトメニューでプロジェクトを切り替えたり、ホストを管理したりできます。広い画面ではファイルを開くとチャットがエディターの右に移動し、最後のファイルを閉じると中央に戻ります。左側でファイル、プロジェクト、Git の変更を、右側でチャットとタスクを選べます。同じツールをもう一度押すと閉じます。境界をドラッグすると幅が変わります。**エージェントと設定**で各エージェントを展開してフックを管理し、**モデルと役割**で既定値を選びます。

スマートフォンでは下部の **チャット**、**ファイル**、**変更**、**ターミナル**、**その他** を使います。**その他** からプロジェクト、タスク、実行ログ、設定、概要を開けます。選択した行を下書きに追加してもエディターは開いたままです。

[公式サイト · ddal.ggak.life](https://ddal.ggak.life) · [デスクトップ版のダウンロード](#対応プラットフォームとダウンロード) · [利用ガイド（韓国語）](docs/USAGE.md)

## はじめに

1. サーバーで SSH を有効にし、UTF-8 のロケールを設定して tmux 3.3–3.7 をインストールします。Windows OpenSSH サーバーには psmux 3.4 以降をインストールし、接続先のユーザーの `PATH` に `psmux.exe` があるフォルダーを追加します。
2. DGL で **SSH ホストを追加** を選びます。ホスト、ポート、ユーザー名を入力し、パスワードまたは秘密鍵を保存します。
3. 初回接続時は、サーバーのコンソールなど別の経路でホスト鍵の SHA-256 フィンガープリントを確認します。画面に表示された値と一致する場合にのみ、その鍵を信頼してください。
4. 既存の tmux セッションを選ぶか、**セッションを作成** を押します。ツールバーからペインを分割したり、サイズを変更したりできます。

セッションの終了後も同じ名前と開始ディレクトリを使いたい場合は、セッションの **…** メニューから **プリセットに登録** を選びます。

デスクトップ版では、**ホスト** 一覧の先頭にある **Local** を選ぶと、SSH を使わずにこのコンピューターのセッションを開けます。macOS と Linux では tmux、Windows では psmux を使います。

### 接続が切れたとき

アプリと接続タブを開いている間にネットワークエラーが発生すると、DGL は **最大 3 回** 再接続を試みます。初回はすぐに、その後は 1 秒間隔で再試行します。
セッションがサーバーに残っていれば、別のクライアントでペインを切り替えていても、そのセッションの現在のウィンドウとアクティブなペインが開きます。

- 復旧中は入力を受け付けません。送信に失敗した入力を再送することもありません。
- 3 回とも失敗したら **もう一度再接続** を、再試行を停止している場合は **更新を再試行** を選びます。
- 認証に失敗した場合やホスト鍵が変わった場合は、自動再試行が止まります。再接続する前に、認証情報や新しいフィンガープリントを確認してください。
- **切断** を選んでも、サーバー上の tmux のジョブは動き続けます。セッション、ウィンドウ、ペインの **削除** を確定すると、対象がサーバー上で終了します。

サーバーに対応バージョンの tmux または psmux がない場合は、通常の SSH シェルが開きます。このシェルで起動したプロセスは、切断時に終了することがあります。

## 主な機能

- **ホストとセッション** — 複数のホストを管理し、セッションやウィンドウの作成、名前の変更ができます。ペインの配置を変えると、他の tmux クライアントにも反映されます。
- **ワークスペース** — デスクトップ版と幅 840 dp 以上の Android ウィンドウでは、セッションのタブをグループに分けて配置できます。幅の狭い Android ウィンドウでは、画面下部のタブで接続を切り替えます。
- **モバイル入力** — ショートカットバーや音量キーのマクロを設定できます。複数行をまとめて送信したり、長押しでテキストを選択してコピーしたりできます。
- **[ファイルのプレビュー](docs/USAGE.md#터미널-링크와-파일-미리보기)** — シェルや AI エージェントが出力したリンクやパスを選ぶと、スクリーンショットや Markdown 文書を表示したり、ソースコードの指定行に移動したりできます。
- **[SFTP ファイル転送と編集](docs/USAGE.md#sftp-파일-전송-experiment)（実験機能）** — リモートフォルダーを参照し、ファイルを送受信したり、DGL で UTF-8 テキストを編集したりできます。デスクトップ版はファイルマネージャーとのドラッグ＆ドロップや、外部エディターで保存した変更の自動アップロードにも対応しています。
- **[AI エージェントの CLI](docs/AGENT_STATUS.md)** — アクティブなペインで CLI を起動し、フォアグラウンドで動作するエージェントの状態や通知を確認できます。ホストごとに連携する CLI を選び、CLI ごとに詳細な状態の収集を有効にできます。
- **[設定の共有と同期](docs/CLOUD_SYNC.md)** — ホストと設定をファイルにエクスポートしたり、ファイルからインポートしたりできます。ファイル同期は実験機能です。SSH のパスワード、秘密鍵、パスフレーズは端末内にのみ保存されます。

**設定 → 一般 → 言語** で表示言語を英語、韓国語、日本語から選べます。

## 対応プラットフォームとダウンロード

デスクトップ版のパッケージと SHA-256 チェックサムは [v0.4.3.403 プレリリース](https://github.com/jujinkim/dgl-client/releases/tag/v0.4.3.403) からダウンロードできます。
ソースのバージョンは **0.5.4.462** です。インストール済みのバージョンは **設定 → アプリについて** で確認できます。

| プラットフォーム | パッケージとインストール方法 | 検証状況 |
|---|---|---|
| Android 14–16 | Android 14 以降向けの APK（4 種類の ABI に対応）と AAB は、Android 専用のリリース工程でビルドします。GitHub Releases には含まれません。 | エミュレーターでのテスト実績があります。実機、キーボード、ネットワーク切り替えの確認は未完了です。 |
| macOS Apple Silicon（ARM64） | ZIP を展開して `DaGaLi.app` を開きます。アプリはアドホック署名済みで、公証は受けていません。 | ビルド、単体テスト、SSH/tmux の検証実績があります。GUI と Keychain の実機確認は未完了です。 |
| Windows x64 | 未署名のポータブル ZIP を展開して `dgl-desktop.exe` を実行します。Store 提出用の未署名 MSIX もあります。 | MSVC によるネイティブビルド、DPAPI、GUI の実機確認はユーザーが行います。Store への提出は今後の予定です。 |
| Linux x86_64 | Ubuntu 24.04 以降で DEB をインストールするか、AppImage を実行します。どちらもシステムのグラフィックスライブラリを使います。 | X11 と Wayland での実機確認は未完了です。[Linux ガイド](docs/LINUX.md) |
| iOS / iPadOS | 未対応 | このリポジトリには iOS アプリのソースコードや Swift/Xcode のビルドターゲットがありません。 |

全プラットフォームで Rust コアとアプリ ID `kim.jujin.dglc` を共有します。Android 版は Compose と xterm.js、デスクトップ版は GPUI と `alacritty_terminal` を使います。
tmux Control Mode は 3.3–3.7 に対応し、実際のサーバーでは 3.3a と 3.7c で検証しています。

## ソースからビルドする

[開発ガイド](docs/DEVELOPMENT.md) に従ってツールを準備し、リポジトリのルートで対象プラットフォームのコマンドを実行します。
パッケージ作成スクリプトは Rustup、Python、pip で 5 種類のランナーをビルドします。初回は Zig と cargo-zigbuild を `.tools/` にインストールします。複数のアプリで同じランナーを使うには、信頼できる環境で `python3 scripts/build_vibe_runners.py` を実行し、出力ディレクトリの絶対パスを `DGL_VIBE_RUNNERS_DIR` に指定します。通常の Cargo ビルドではビルド環境用のランナーだけを組み込みます。

### Android

JDK 17、Android SDK と NDK、Rust を使って Debug APK をビルドし、検証します。

```sh
./gradlew :androidApp:assembleDebug
python3 scripts/collect_rust_android.py
```

検証と配布のスクリプトは、元の Debug APK をそのまま使い、コピーを作成しません。
Google Play の内部テストに配布するには、`main` から **Publish DGL internal test** ワークフローを手動で実行します。
署名鍵、サービスアカウントのシークレット、初回登録の手順は [Google Play の設定ガイド](docs/DEVELOPMENT.md#google-play-내부-테스트-수동-배포) を参照してください。

### macOS

Xcode と Metal Toolchain をインストールしてから、アプリをパッケージ化します。

```sh
python3 scripts/package_rust_mac.py
```

### Linux

Ubuntu 24.04 x86_64 で DEB と AppImage を作成します。必要なパッケージは [Linux のビルドガイド](docs/LINUX.md) を参照してください。

```sh
python3 scripts/package_rust_linux.py
```

### Windows

`scripts/run_windows.cmd` でビルドメニューを開くか、PowerShell で次のコマンドを実行してポータブル ZIP を作成します。

```powershell
.\scripts\build_windows.ps1
```

テストを実行するには `-Test`、Store 用の MSIX も作成するには `-Msix` を指定します。
メニューの 1 と 3 では、ビルドと選択したテストが成功すると、ローカルで実行中の Release 版を終了し、新しい実行ファイルに置き換えて起動します。
必要なツールと CI の手動実行手順は [Windows ガイド](docs/WINDOWS.md) を参照してください。

### 出力先

| ビルド成果物 | パス |
|---|---|
| Android Debug APK | `androidApp/build/outputs/apk/debug/androidApp-debug.apk` |
| Android Release AAB | `androidApp/build/outputs/bundle/release/androidApp-release.aab` |
| macOS | `artifacts/rust-candidate/mac/DaGaLi.app` |
| Linux DEB | `artifacts/rust-candidate/linux/dagali_<version>_amd64.deb` |
| Linux AppImage | `artifacts/rust-candidate/linux/DaGaLi-<version>-x86_64.AppImage` |
| Windows ZIP | `artifacts/rust-candidate/windows/dgl-rust-windows-x64.zip` |

アプリアイコンは Android ではアダプティブアイコンとモノクロアイコン、macOS では ICNS、Windows では実行ファイルのリソース、Linux では DEB と AppImage 内の PNG として組み込まれます。
元のデータと再生成の手順は [アプリアイコンガイド](assets/app-icon/README.md) を参照してください。通常のビルドに変換ツールは不要です。

## ドキュメント

以下のガイドは韓国語で書かれています。

- [ドキュメント一覧](docs/README.md) · [利用ガイド](docs/USAGE.md) · [開発ガイド](docs/DEVELOPMENT.md)
- [アーキテクチャ](docs/ARCHITECTURE.md) · [スクリプト](scripts/README.md)
- [検証範囲](docs/VALIDATION.md) · [残りのタスク](TASKS.md) · [セキュリティ](docs/SECURITY.md)
- [プロジェクトの履歴](docs/HISTORY.md)

## ライセンス

DGL 本体は [Apache License 2.0](LICENSE) のもとで配布しています。依存コンポーネントのライセンスは [サードパーティに関する通知](THIRD_PARTY_NOTICES.md) を参照してください。
