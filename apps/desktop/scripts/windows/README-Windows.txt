Quotio Desktop · Windows x64

简体中文

推荐使用 Windows 11 x64。安装向导和应用界面提供简体中文和英文。
界面默认跟随系统，进入“通用 → 语言”可切换并保存。
安装版从开始菜单打开 Quotio 设置。便携版请先完整解压到可写目录，
再运行 quotio-desktop.exe。程序默认驻留在任务栏托盘，可从隐藏图标中找到。
如需直接进入设置，可在快捷方式的目标末尾追加空格和 --show-settings。

连接 Antigravity（反重力）
在“账号 → 添加账号”中搜索 Google 或反重力，选择 Antigravity。
“使用 Google 账号登录”会启动官方浏览器授权。已登录可选“使用当前已登录的账号”。
需要安装支持 usage --json 的 Google 官方 Antigravity CLI，安装包不包含此组件。
安装说明见 https://antigravity.google/docs/getting-started/
请使用默认安装位置 %LOCALAPPDATA%\agy\bin\agy.exe。
Quotio 跟踪 CLI 当前登录的一个账号。凭据由官方 CLI 保管，移除绑定不会退出 Google。
额度和重置时间以官方返回为准。可在“通用 → 自动刷新”设置间隔或选择手动刷新。
此连接不通过代理转发请求。

打开竖版看板
左键单击任务栏右下角的 Quotio 图标。如看不到，请先展开隐藏图标。
也可以在“账号”页单击“打开看板”。右键托盘图标可刷新、打开设置或退出。

用量趋势
侧栏“用量趋势”默认打开“总量”，右侧依次为 Codex 与 Antigravity。
总量按日期堆叠不同工具的 Token。绿色为 Codex 账号，蓝色为反重力本机用量。
点击图例可筛选。悬停查看每段数值。反重力本机数据包含此电脑留存的
Antigravity 和 Antigravity CLI 日志中的输入、缓存读取及输出计数，按本地日期
和会话步骤去重，可能包含本机其他账号。未同步到此电脑的用量无法计入。
只缓存计数、日期、文件状态和哈希标识，原始对话内容不会复制到数据库。
Codex 通过官方 Windows 桌面应用读取当前登录账号的每日 Token，涵盖多台设备。
请先在官方客户端使用 ChatGPT 账号登录。首次无缓存时查询，之后重启和切换页面
直接读取本地缓存。点击“同步”更新 Codex，切换官方账号后请手动同步。
使用密钥登录、旧客户端或部分账号可能没有历史数据。
反重力每次刷新成功时记录额度百分比，从首次采集开始，不补填安装前的历史。
在下拉框选择模型及额度窗口，按日、周、月或最近 24 小时查看。柱高表示
最后观测值，标记表示最低值。空白为未采集，跨重置区间不能直接折算消耗量。
Codex 与反重力都可按日、周一开始的自然周及自然月查看。悬停查看详情，
用“上一段”和“下一段”切换时间范围。账号行的图表按钮可打开对应明细。
本地额度记录按账号分开，保留最近 400 天。在“托盘”中可暂停记录或清除本地
历史，不影响官方账号历史。程序退出后不会继续采集。

关闭设置窗口后，程序仍在托盘运行。升级或卸载前请先从托盘退出。
升级前请备份数据，避免同一时间运行安装版和便携版。两者会共享用户数据。
卸载可通过 Windows 设置中的“应用”完成，用户配置和账户数据会保留。

此包是基于下列仓库构建的社区版本，未进行 Authenticode 代码签名。
Windows 可能显示未知发布者提示。请从可信来源获取并核对 SHA-256。
应用内更新沿用上游 nguyenphutrong/quotio 的渠道和签名验证。

English

Windows 11 x64 is recommended. Open Quotio from the Start menu for settings.
For the portable version, extract all files to a writable folder and run
quotio-desktop.exe. It starts in the notification area. Use the tray icon
or pass --show-settings to open settings.
Use General > Language to select English, Simplified Chinese or the system default.

To monitor Antigravity, install Google's official Antigravity CLI with support
for usage --json at %LOCALAPPDATA%\agy\bin\agy.exe. The CLI is distributed
separately. See https://antigravity.google/docs/getting-started/
Choose Accounts > Add account > Antigravity. Sign in with Google in your
browser or use the current CLI account. Quotio follows one active profile.
Credentials stay with the CLI. Removing the connection leaves Google signed in.
Set the interval in General > Auto-refresh. This connection has no proxy integration.

Left-click the notification area icon for the vertical dashboard or select
Open dashboard on the Accounts page. Right-click the icon for the app menu.

Usage trends
Usage trends opens on Total, followed by Codex and Antigravity. Each bar
stacks Codex account tokens (green) and Antigravity tokens on this PC (blue).
Select a legend entry to filter. Hover to inspect counts. Antigravity totals
use local input, cache reads and output by local date, deduplicated by session
and step. These can span local accounts. Only counters, dates, file metadata
and hashed identifiers are cached. No transcript text is copied.
Codex reads daily account totals
across devices from the official Windows Codex app. Sign in there with ChatGPT.
The first request populates a local cache. Relaunching or navigating does not
request a new history. Click Sync for fresh data or after switching accounts.
API-key sign-in is not supported.
Each successful Antigravity refresh records the percentage left per account,
model and window. The last balance and low are shown for each period.
Gaps indicate unobserved periods. Balances cannot reconstruct exact consumption
across resets. Sampling starts at the first observation and stops on app exit.
Use Day, Week (Monday start), Month or the additional 24h view for Antigravity.
Hover to inspect totals, use Earlier and Later to navigate. Local observations
are retained for 400 days. Tray settings can pause or clear local history.

Closing settings keeps the tray app running. Quit from the tray before
upgrading or uninstalling and back up your data first. The installed and
portable editions share user data. Run only one copy at a time.
Uninstall from Windows Settings > Apps. User settings and accounts are kept.

This community build is unsigned. Windows may show an unknown publisher
warning. Verify the SHA-256 checksum using a trusted copy of the manifest.
In-app updates use the upstream nguyenphutrong/quotio channel and signature
verification. The setup wizard was built with Inno Setup.

Source  https://github.com/CarlCypress/quotio
License  See LICENSE.txt, Inter-OFL.txt and THIRD-PARTY-NOTICES.txt.
