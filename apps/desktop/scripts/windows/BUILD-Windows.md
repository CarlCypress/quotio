# Quotio Windows x64 构建指南

安装脚本位于 `apps/desktop/scripts/windows`，复用 `apps/desktop` 和 `apps/cli` 的源代码及锁定依赖。桌面版的版本号取自 `apps/desktop/Cargo.toml`。

## 构建环境

在 Windows x64 上准备好 Rust stable MSVC、Visual Studio 2022 C++ Build Tools、Windows 11 SDK、Python 3.11 以上版本和 Pillow。确保命令行可以找到 cargo 和 python。推荐解压到较短的路径。

已验证的环境为 Rust 1.101.0、MSVC 14.44、Windows SDK 10.0.26100.0、Python 3.12.7、Pillow 10.4.0 和 Inno Setup 6.7.3。脚本会用 Windows SDK 的 rc.exe 生成图标和版本资源，按实际导入表从 Visual Studio 的 Redist 目录复制应用所需的运行库。

## 生成本地发布文件

在仓库根目录运行下列 PowerShell 命令。使用新的输出目录。编译器和语言文件只用于打包，不会装到最终用户的机器上。

~~~powershell
$ErrorActionPreference = 'Stop'
$tools = '.\apps\desktop\target\pack-tools'
New-Item -ItemType Directory -Path $tools -Force | Out-Null
$compiler = Join-Path $tools 'inno.nupkg'
$zh = Join-Path $tools 'ChineseSimplified.isl'
Invoke-WebRequest 'https://api.nuget.org/v3-flatcontainer/tools.innosetup/6.7.3/tools.innosetup.6.7.3.nupkg' -OutFile $compiler
Invoke-WebRequest 'https://raw.githubusercontent.com/jrsoftware/issrc/cbea1b6e3e14bf57f315abc1ef7b1af5c21bc744/Files/Languages/ChineseSimplified.isl' -OutFile $zh
if ((Get-FileHash $compiler).Hash -ne 'F780898E402FF80612CC8D9FCB8C6E02932BD1CB4C900FFDAA31F9341CFB49F4') { throw 'Unexpected compiler package' }
if ((Get-FileHash $zh).Hash -ne 'E0B0B350E2245F3C5E65586DFE43D574F6E7F06F2261149ABA284954B3FC9A8D') { throw 'Unexpected translation file' }
python -m zipfile -e $compiler "$tools\inno"
if ($LASTEXITCODE) { throw 'Could not extract compiler' }
$iscc = Join-Path $tools 'inno\tools\ISCC.exe'
if ((Get-AuthenticodeSignature $iscc).Status -ne 'Valid') { throw 'Check Inno Setup signature' }
python .\apps\desktop\scripts\windows\release.py --iscc $iscc --chinese $zh --output .\dist\windows-x64
if ($LASTEXITCODE) { throw 'Build failed' }
~~~

生成的 Setup.exe 支持中文和英文向导、按用户安装、开始菜单、可选桌面图标及系统卸载。便携 ZIP 包含相同的程序和运行库。SHA256SUMS.txt 使用常见的 sha256sum 格式，重新签名或改包后应重新计算校验值。

## 验证和发布

桌面端的 Antigravity 连接通过官方 CLI 完成授权及查询。Windows 默认安装路径为
`%LOCALAPPDATA%\agy\bin\agy.exe`。在本地已登录并有权查询该账号额度时，可以在
`apps/desktop` 目录运行下列可选测试。测试不启动浏览器，也不打印账号或凭据。

~~~powershell
cargo test --locked --release --target x86_64-pc-windows-msvc --bin quotio-desktop
cargo test --locked --release --target x86_64-pc-windows-msvc --bin quotio-desktop live_antigravity_quota -- --ignored --nocapture
cargo test --locked --release --target x86_64-pc-windows-msvc --bin quotio-desktop live_codex_usage -- --ignored --nocapture
~~~

首次使用可在“账号 → 添加账号 → Antigravity”启动浏览器授权，也可用
`--connect-antigravity --show-settings` 启用对已登录账号的跟踪。演示、快照模式不会调用官方 CLI。

验证趋势页时，用 `--show-trends` 打开总量，或用 `--show-antigravity-trends` 打开反重力。
Token 缓存位于本地应用数据目录的 `codex-usage.sqlite3` 和 `antigravity-tokens.sqlite3`。
重启或重新进入页面时，已有 Codex 历史的同步时间应保持不变。
Codex 测试需要 Windows 官方商店版 Codex 已通过 ChatGPT 登录，使用 app-server 的
`account/usage/read`，测试只报告记录条数。反重力的 SQLite 文件位于当前用户的本地应用数据
目录，名为 `antigravity-history.sqlite3`。打包不包含任何账号用量或历史文件。

1. 运行安装程序，确认开始菜单能打开设置，任务栏托盘可打开额度窗口。可以用下列命令打开示例设置窗口，避免启动真实账户服务。测试结束后从托盘退出。

~~~powershell
& "$env:LOCALAPPDATA\Programs\Quotio\quotio-desktop.exe" --fixture .\apps\desktop\fixtures\design-snapshot.json --show-settings
~~~

2. 保留应用 ID，确认覆盖安装和卸载正常。安装程序不会删除账户、使用记录或偏好设置。切换安装版和便携版时先从托盘退出正在运行的版本。
3. 此脚本只生成本地未签名文件。为正式发布做 Authenticode 签名时，先签暂存的主程序，再生成安装包和 ZIP，最后签安装包。使用自己的发布证书并重新生成校验清单。不要将证书私钥放进源码。
4. 项目的应用内更新默认使用 nguyenphutrong/quotio 的签名渠道。安装包不作为应用内更新载荷。自行维护更新渠道时需按 apps/desktop/PACKAGING.md 单独配置。发布前请在干净的目标系统上测试真实账户、升级及恢复流程。

构建工具来自 [Tools.InnoSetup](https://www.nuget.org/packages/Tools.InnoSetup/6.7.3) 和 [Inno Setup 官方语言资源](https://jrsoftware.org/inno-setup/translations)。
