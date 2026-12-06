# asmrone-master

一个用 Rust 编写的 [asmr.one](https://asmr.one) 终端客户端：浏览、下载、校验、播放 ASMR 作品，全部在命令行里完成。

原项目 [ASMRManager](https://github.com/slqy123/ASMRManager) 是 Python 实现，依赖 IDM / aria2 做下载。本项目是一次原生重写——不依赖任何外部下载器，自带流式下载器、断点续传、SQLite 本地库和一个 Ratatui 全屏播放器。

```
  █████╗ ███████╗███╗   ███╗██████╗  ██████╗ ███╗   ██╗███████╗
 ██╔══██╗██╔════╝████╗ ████║██╔══██╗██╔═══██╗████╗  ██║██╔════╝
 ███████║███████╗██╔████╔██║██████╔╝██║   ██║██╔██╗ ██║█████╗
 ██╔══██║╚════██║██║╚██╔╝██║██╔══██╗██║   ██║██║╚██╗██║██╔══╝
 ██║  ██║███████║██║ ╚═╝ ██║██║  ██║╚██████╔╝██║ ╚████║███████╗
 ╚═╝  ╚═╝╚══════╝╚═╝     ╚═╝╚═╝  ╚═╝ ╚═════╝ ╚═╝  ╚═══╝╚══════╝
```

---

## 目录

- [特性](#特性)
- [安装与构建](#安装与构建)
  - [一键安装脚本](#一键安装脚本linux--macos--windows)
  - [从源码构建](#从源码构建)
  - [Shell 补全](#shell-补全)
- [快速开始](#快速开始)
- [目录结构](#目录结构)
- [配置](#配置)
- [命令参考](#命令参考)
  - [全局选项](#全局选项)
  - [browse](#asmrone-master-browse--只读发现)
  - [dl](#asmrone-master-dl--下载)
  - [library](#asmrone-master-library--本地作品管理)
  - [player](#asmrone-master-player--播放器)
  - [其他命令](#其他命令)
- [存储预算与预估](#存储预算与预估)
- [播放器](#播放器)
- [架构说明](#架构说明)
- [开发](#开发)

---

## 特性

| 能力 | 说明 |
|---|---|
| **原生下载** | 基于 `reqwest` 流式下载，无需 IDM / aria2 |
| **只读浏览** | `browse` 先筛选后下载：标签、声优、社团、评分、价格、时长、排序 |
| **断点续传** | `.part` 临时文件 + HTTP `Range`，中断后按剩余字节续传 |
| **容量预估** | `--dry-run` 在下载任何字节前给出精确体积与预算结论 |
| **本地库** | SQLite 记录作品元数据、标签、声优、播放列表、评分、恢复记录 |
| **完整性校验** | 用 xxh3-128 流式哈希比对服务端摘要，发现损坏文件 |
| **库内增删** | `library remove` 可连同磁盘文件删除作品，真正回收空间 |
| **TUI 播放器** | Ratatui 全屏界面，歌词同步滚动、封面渲染、远程作品按需缓存播放 |
| **代理支持** | `http` / `https` / `socks5`，裸 `host:port` 自动补全 |
| **云端同步** | 评分、评论、收听状态双向同步；本地与云端播放列表管理 |
| **限速与重试** | 并发信号量 + RPS 节流 + 指数退避重试 |
| **自适应表格** | 全局 `--pretty` 让列表按终端宽度排版，超长字段截断为 `...`，CJK 全角字符对齐不错位 |

---

## 安装与构建

### 前置要求

- Rust **1.85+**（项目使用 `edition = "2024"`）
- 播放器需要能渲染 Unicode 的终端；封面渲染额外需要 Sixel / Kitty / iTerm2 之一（不支持时自动降级为 Halfblocks）

### 一键安装脚本（Linux / macOS / Windows）

不想装 Rust 工具链时，用发布页上的预编译二进制即可。脚本会自动识别 CPU 架构（x86_64 / arm64）与操作系统，下载对应的 Release 包并放到 `PATH` 里。

**Linux / macOS：**

```bash
curl -fsSL https://raw.githubusercontent.com/fireinrain/asmrone-master/master/install.sh | sh
```

**Windows（PowerShell）：**

```powershell
irm https://raw.githubusercontent.com/fireinrain/asmrone-master/master/install.ps1 | iex
```

脚本支持环境变量 / 参数覆盖版本与安装目录：

| 平台 | 版本 | 安装目录 |
|---|---|---|
| Linux / macOS | `ASMRONE_VERSION=0.3.0` | `ASMRONE_INSTALL_DIR=/usr/local/bin` |
| Windows | `-Version 0.3.0` | `-InstallDir C:\Tools\bin` |

安装位置的选择策略：

- Linux / macOS：`/usr/local/bin` 可写时用它，否则退到 `~/.local/bin`（无权限时自动加 `sudo`）
- Windows：默认 `%LOCALAPPDATA%\Programs\asmrone-master`，并写入用户级 `Path`

```bash
# 指定版本与目录
ASMRONE_VERSION=0.3.0 ASMRONE_INSTALL_DIR="$HOME/bin" sh install.sh

# Windows
.\install.ps1 -Version 0.3.0 -InstallDir C:\Tools\bin
```

> Alpine 等 musl 发行版无法运行 glibc 预编译二进制，请改用 `cargo install asmrone-master`。

### 从源码构建

```bash
git clone https://github.com/fireinrain/asmrone-master.git
cd asmrone-master

cargo build --release
./target/release/asmrone-master --help
```

安装到 `PATH`：

```bash
cargo install --path .
```

也可以直接从 crates.io 安装（包名 `asmrone-master`，安装后命令同为 `asmrone-master`）：

```bash
cargo install asmrone-master
```

`rusqlite` 使用 `bundled` 特性，SQLite 随二进制静态编译，无需系统库。

### Shell 补全

`completion` 子命令在运行时由 clap 定义生成脚本，无需配置文件或登录即可使用：

```bash
# zsh
asmrone-master completion zsh > "${fpath[1]}/_asmrone-master"

# bash
asmrone-master completion bash > /etc/bash_completion.d/asmrone-master

# fish
asmrone-master completion fish > ~/.config/fish/completions/asmrone-master.fish

# PowerShell
asmrone-master completion powershell | Out-String | Invoke-Expression
```

补全脚本包含全部子命令、选项，以及枚举型参数的候选值。bash 与 zsh 可直接 Tab 出完整取值：

| 参数 | 候选值 |
|---|---|
| `--sort` | `create_date`、`rating`、`release`、`dl_count`、`price`、`rate_average_2dp`、`review_count`、`id`、`nsfw`、`random` |
| `--progress` | `marked`、`listening`、`listened`、`replay`、`postponed`、`none` |
| `config tags --strategy` | `common_only`、`accept_all`、`except_rejected` |
| `config tagger` | `tag`、`tagw` |
| `pl create --privacy` | `0`（private）、`1`（unlisted）、`2`（public） |
| `--age` / `--no-age` | `all`、`r18` |
| `--lang` / `--no-lang` | `JPN`、`CHI`、`ENG`、`KOR` |
| `completion` | `bash`、`zsh`、`fish`、`powershell`、`elvish` |

`--age`/`--lang` 只做提示、不做校验：服务端随时可能新增取值，写死候选会让合法输入被拒。
`config tags --strategy` 仍接受 `common`、`all`、`rejected` 三个旧短名，但它们不出现在补全列表中。

fish 与 PowerShell 由 clap_complete 生成时，位置参数（如 `config tagger` 的 `NAME`、`completion` 的 `SHELL`）以及 PowerShell 的取值候选不带提示，这是生成器本身的限制；对应取值在 bash / zsh 下都能 Tab 出来。

fish 还有一条更隐蔽的限制：它只处理两层子命令路径，**三级子命令的选项不会出现在 fish 脚本里**。当前项目里三级命令共 5 个（`config proxy set`、`config proxy clear`、`config proxy show`、`library view refresh`、`library view remove`），它们都没有长选项，所以实际无损失。但若将来给其中任何一个加选项，fish 用户会静默失去补全，而 bash / zsh / PowerShell 用户不受影响。

`cli::tests::every_command_and_option_reaches_the_script` 会在四种 shell 上逐条核对命令名与选项，上述情况一旦发生即测试失败。

### `self` 命令

`self` 管理这份安装本身，和 `completion` 一样在加载配置与数据库之前处理，所以数据目录被删掉后 `self uninstall` 仍然能跑：

| 命令 | 说明 |
|---|---|
| `self show` | 打印版本号、构建时间、产品名 `ASMRONE-MASTER` 与仓库地址 |
| `self update` | 二次确认后调用官方安装脚本，把当前二进制替换为最新版本 |
| `self uninstall` | 二次确认后删除二进制，数据目录保留 |
| `self uninstall --all` | 二次确认后删除二进制 **和** 整个数据目录 |

```bash
asmrone-master self show
asmrone-master self update
asmrone-master self uninstall --all
```

构建时间由 `build.rs` 在编译时写入二进制，尊重 `SOURCE_DATE_EPOCH` 以便可复现构建；未设置时取编译当时的墙上时间，运行时用 `chrono` 格式化为 UTC。

确认提示只认 `y` / `yes`：空行、其他输入、以及非交互终端（例如管道、CI）一律视为拒绝，避免脚本误删。Windows 下运行中的二进制被系统锁定，`update` 会先把它改名为 `.old` 再调 PowerShell 安装脚本，失败则回滚；`uninstall` 同样先改名，再交给后台 `cmd` 在进程退出后删除。

---

## 快速开始

```bash
# 1. 首次运行会自动生成配置与目录
asmrone-master doctor

# 2. 登录（默认是 guest 游客账号，部分写操作受限）
asmrone-master auth status

# 3. 先只读浏览，判断值不值得下载
asmrone-master browse search 耳かき --min-rate 4.0 --limit 10

# 4. 查看作品详情
asmrone-master info RJ01685011

# 5. 预览下载体积（不下载任何字节）
asmrone-master dl get RJ01685011 --dry-run

# 6. 真正下载
asmrone-master dl get RJ01685011 --cover

# 7. 确认入库（download/ → storage/）
asmrone-master library store RJ01685011

# 8. 播放
asmrone-master player RJ01685011
```

> **提示**：`RJ`、`VJ`、`BJ` 编号和远程数字 id 都可以作为参数，程序会自动互转；带前导零的写法（如 `RJ001685011`）同样可用。

---

## 目录结构

所有数据集中在一个根目录下，默认 `~/.asmrone-master/`，可用环境变量 `ASMRONE_HOME` 覆盖：

```
~/.asmrone-master/
├── config.toml     配置（首次运行自动生成，带注释）
├── data/           SQLite 数据库 asmrone.db
├── download/       下载暂存区：未入库作品的落盘位置
├── storage/        正式库：用户确认入库后的作品
├── cache/          封面缓存、登录令牌、远程播放缓冲
└── log/            tracing 日志
```

### `download/` 与 `storage/` 的区别

这是两个职责完全不同的目录，理解它们的关系很重要：

| | `download/` | `storage/` |
|---|---|---|
| **定位** | 暂存区 / 未完成品 | 正式库 / 已入库 |
| **写入时机** | `dl get` 直接写这里 | 执行 `library store` 后才出现 |
| **内容状态** | 可能含 `.part` 半截文件 | 只含完整成品 |
| **数据库标记** | `stored = 0` | `stored = 1` |
| **可否随意删除** | 可以 | 等于删收藏 |

一个作品的完整生命周期：

```
远程服务器
    │  asmrone-master dl get RJ123456
    ▼
download/RJ123456/        ← 下载落盘，中断会留 .part
    │  asmrone-master library store RJ123456
    ▼
storage/RJ123456/         ← 逐文件搬移完成，download 原件被删除
```

`store` 是**逐文件搬移**而非整目录 `rename`（为支持跨分区），全部成功后才删除源目录。因此中途失败时，`download/` 里剩下的文件仍可重试。

读取时优先 `storage/`：`library which`、`open`、`player` 默认取正式库副本，加 `--download` 才看暂存区。

### 可选的 `view/` 目录

配置 `view_path` 后，`library view refresh` 会为每个已入库作品在 `view/` 下建立软链接。它不存真实文件，只是给 Jellyfin / Plex 这类媒体扫描器用的展示层。

---

## 配置

配置文件是 `~/.asmrone-master/config.toml`，首次运行自动生成并附带注释。可以直接编辑，也可以用 `asmrone-master config` 子命令就地修改（**保留原有注释和格式**）。

### 完整配置项

```toml
# 账号；默认 guest 游客，写操作（投票、挂标签）会受限
username = "guest"
password = "guest"

# 代理：http / https / socks5；裸 host:port 视为 http；空字符串表示直连
proxy = "socks5://127.0.0.1:7890"

# API 主机，留空则用 api.asmr.one
api_channel = "api.asmr.one"
api_max_concurrent_requests = 3
api_max_requests_per_second = 3
# 同时传输的文件数，与上面的 API 并发相互独立
download_concurrency = 4

# 下载暂存区与正式库路径
download_path = "/home/user/.asmrone-master/download"
storage_path = "/home/user/.asmrone-master/storage"

# 可选的软链接展示目录
# view_path = "/mnt/media/asmr"

# 标签策略：common_only / accept_all / except_rejected
tag_strategy = "common_only"
# 命中这些标签名的作品会被跳过
tag_filter = []
# 拉取元数据时使用的标签接口：tag 或 tagw
default_tagger = "tag"

fetch_cover = false
display_cover = false

# 存储预算，0 表示不限制（详见下一节）
max_storage_bytes = 0

# 播放列表别名：允许在命令里用短名代替云端 id
[playlist_aliases]
liked = "__SYS_PLAYLIST_LIKED"
marked = "__SYS_PLAYLIST_MARKED"

# 云端同步开关：pull/push 默认只同步被启用的字段
# 全部为 false 时视为「未配置」，仍会同步全部字段；可用 --all 显式覆盖
[sync]
star = false
comment = false
progress = false
playlist = false
```

### 文件名过滤规则

通过 `[[filename_filters]]` 数组表配置，可排除或只保留特定文件：

```toml
[[filename_filters]]
regex = ".*\\.wav$"
type = "exclude"          # exclude | include
range = "file"            # file | directory | all
excat_match = false       # 注意：键名沿用 Python 原项目的拼写
ignore_case = true
disable_when_nothing_to_download = true
disable_order = 1
```

当一条规则导致作品「没有任何可下载文件」时，`disable_when_nothing_to_download` 为真则放宽该规则，避免整部作品因过滤而无法下载。

### 常用配置命令

```bash
asmrone-master config show                    # 打印配置内容
asmrone-master config path                    # 打印路径布局
asmrone-master config account USER PASS       # 设置账号
asmrone-master config channel api.asmr.one    # 设置 API 主机
asmrone-master config proxy set socks5://127.0.0.1:1080
asmrone-master config proxy clear
asmrone-master config proxy show
asmrone-master config download-dir /data/dl
asmrone-master config storage-dir /data/lib
asmrone-master config budget 10GB             # 设置预算
asmrone-master config budget                  # 查询当前预算
asmrone-master config view-dir /mnt/media/asmr # 设置软链接目录
asmrone-master config view-dir                # 查询；传空字符串可关闭
asmrone-master config tagger tagw             # tag 或 tagw
asmrone-master config tags --show             # 查看标签策略与过滤
asmrone-master config tags --strategy accept_all --filter noisy,quiet
```

> 修改后的配置会在下一条命令启动时生效；`config` 系列命令通过 `toml_edit` 就地改写，注释与排版都会保留。

---

## 命令参考

### 全局选项

`--pretty` 是全局标志，可放在子命令前或后，对所有列表型输出生效：

| 选项 | 说明 |
|---|---|
| `--pretty` | 以自适应终端宽度的表格渲染列表；超长字段截断为 `...` |

默认输出保持固定宽度、无边框的紧凑风格，便于 `grep`、`awk` 等管道处理。加上 `--pretty` 后切换为 `psql` 风格的表格：按终端实际宽度分配列宽，短列（编号、评分、日期、下载量）保持完整，只有真正超长的 `title`、`tags`、`circle` 才会被截断。截断按**显示宽度**计算，CJK 全角字符不会被切坏，也不会产生乱码替换符。

```bash
asmrone-master browse search 护士 --limit 20 --pretty
asmrone-master --pretty library list --size
asmrone-master vote show RJ01685011 --pretty
```

生效范围：`browse`（`latest`/`popular`/`rec`/`search`）、`library list`、`vote list`/`vote show`、`pl list`/`pl works`。输出被管道接管、拿不到终端宽度时回退到 120 列。

### `asmrone-master browse` — 只读发现

浏览、筛选、判断，不会下载任何文件，也不会写入数据库。

| 子命令 | 说明 |
|---|---|
| `latest` | 最新发布，支持 `--subtitle` |
| `popular` | 当前热门 |
| `rec` | 推荐作品 |
| `search [KEYWORD]...` | 搜索；`!词` 表示排除，也可只用结构化筛选 |

分页与排序参数（四个子命令共享）：

| 选项 | 说明 |
|---|---|
| `--page <N>` / `--page-size <N>` | 起始页与每页数量（默认 1 / 20） |
| `--limit <N>` | 目标条数，跨页拉取直到满足 |
| `--sort <KEY>` | 排序键：`create_date`、`rating`、`release`、`dl_count`、`price`、`rate_average_2dp`、`review_count`、`id`、`nsfw`、`random` |
| `--asc` | 升序（默认降序） |

结构化筛选（仅 `search` 支持，全部可重复）：

| 选项 | 说明 |
|---|---|
| `--tag <NAME>` / `--no-tag <NAME>` | 包含 / 排除标签 |
| `--va <NAME>` / `--no-va <NAME>` | 包含 / 排除声优 |
| `--circle <NAME>` / `--no-circle <NAME>` | 包含 / 排除社团 |
| `--age <AGE>` / `--no-age <AGE>` | 包含 / 排除年龄分级，如 `all`、`r18` |
| `--lang <LANG>` / `--no-lang <LANG>` | 包含 / 排除语言，如 `JPN`、`CHI` |
| `--min-rate <F>` / `--max-rate <F>` | 评分区间 |
| `--min-sell <N>` / `--max-sell <N>` | 下载量区间 |
| `--min-price <N>` / `--max-price <N>` | 价格区间 |
| `--min-duration <TIME>` / `--max-duration <TIME>` | 时长区间，支持 `10` 或 `10:00` |

```bash
asmrone-master browse search 耳かき --tag 添い寝 --min-rate 4.5 --limit 20
asmrone-master browse search --va 五十嵐ナナ --age r18 --sort dl_count --limit 10
asmrone-master browse popular --sort dl_count --limit 10
asmrone-master browse latest --subtitle --limit 5
```

标签筛选默认按 `default_tagger` 的命名规则拼接查询串，可在 `config tagger` 中调整。

### `asmrone-master dl` — 下载

| 子命令 | 说明 |
|---|---|
| `get <ID>...` | 按 RJ/VJ/BJ 编号下载 |
| `search <KEYWORD>...` | 搜索并下载匹配作品，`!词` 表示排除 |
| `latest` | 下载最新作品 |
| `popular` | 下载当前热门 |
| `rec` | 下载推荐作品 |
| `update <ID>...` | 只刷新元数据与恢复记录，不下载文件 |

通用选项（所有下载子命令共享）：

| 选项 | 说明 |
|---|---|
| `--overwrite` | 覆盖磁盘上已存在的文件 |
| `--force` | 即使已入库也重新下载 |
| `--cover` | 同时下载封面 |
| `--concurrency <N>` | 并行下载文件数，覆盖 `download_concurrency` |
| `--dry-run` | 只报告体积与预算，不写任何字节 |

`search` / `latest` / `popular` / `rec` 额外支持与 `browse` 相同的筛选、排序参数，以及 `--page`、`--page-size`、`--limit`。`--limit` 会跨页拉取直到凑够目标条数，而不是截断第一页。

```bash
asmrone-master dl search 耳かき --limit 5
asmrone-master dl latest --limit 10 --dry-run
asmrone-master dl get RJ01685011 RJ01685012 --concurrency 8
```

### `asmrone-master library` — 本地作品管理

| 子命令 | 说明 |
|---|---|
| `list [KEYWORD]` | 列出本地库作品；`--stored` 只列已入库，`--held` 只列标记持有，`--size` 显示体积 |
| `which <ID> [--show]` | 打印作品路径；`--show` 同时在文件管理器中打开 |
| `store <ID>... [--replace]` | 从 `download/` 搬入 `storage/` |
| `check <ID>...` | 核对磁盘与数据库状态是否一致 |
| `verify [ID]...` | 用 xxh3-128 校验文件；`--offline` 跳过哈希只查缺失，`--all` 校验下载目录全部作品 |
| `diff <ID>` | 对比本地文件与记录的远程文件列表 |
| `recover <ID>` | 重新下载缺失文件；`--regex` 限定路径，`--ignore-filter` 忽略文件名过滤 |
| `stats` | 报告库体积、作品数、预算使用率 |
| `prune [--apply]` | 扫描残留 `.part` 与空目录；`--apply` 才真正删除 |
| `hold <ID> [-c TEXT] [--clear]` | 标记作品为持有并附备注；`--clear` 取消标记 |
| `remove <ID>... [--files] [--storage-only] [--dry-run]` | 从库中删除作品；默认只删数据库记录，`--files` 连同磁盘文件一起删 |
| `view refresh` / `view remove <ID>` | 管理 `view/` 下的软链接 |

```bash
asmrone-master library list --stored --size
asmrone-master library verify --all
asmrone-master library recover RJ01685011 --regex "track0[1-3]"
asmrone-master library prune            # 先预览
asmrone-master library prune --apply    # 确认删除
asmrone-master library remove RJ01685011 --files --dry-run   # 先确认再删
asmrone-master library hold RJ01685011 --clear
```

> `library remove` 是唯一能从命令行回收磁盘空间的方式。建议先加 `--dry-run` 看清将要删除的内容，再执行真实删除。

### `asmrone-master player` — 播放器

| 参数 | 说明 |
|---|---|
| `[ID]` | 播放已入库作品；未下载的作品会按需缓存播放 |
| `--dir <DIR>` | 直接播放指定目录的音频 |
| `--title <TITLE>` | 覆盖标题栏文字 |
| `--no-cover` | 禁用封面渲染 |

详见 [播放器](#播放器) 一节。

### 其他命令

| 命令 | 说明 |
|---|---|
| `asmrone-master info <ID> [--json] [--local] [--save]` | 作品详情；`--local` 完全离线读库，`--save` 只存元数据不下载 |
| `asmrone-master open <ID> [--download]` | 在系统文件管理器中打开作品目录 |
| `asmrone-master review <ID> [--star N] [--comment T] [--progress S] [--push] [--push-only]` | 评分 / 评论 / 收听状态；未入库作品加 `--push` 可直接写云端 |
| `asmrone-master pl list/works/create/add/drop/remove` | 本地与云端播放列表管理；支持 `[playlist_aliases]` 短名 |
| `asmrone-master vote list/cast/attach/show` | 标签列表、投票、挂标签、查看作品标签（需真实账号） |
| `asmrone-master sync pull/push/whoami` | 评价数据云端同步；受 `[sync]` 开关控制，`--all` 可覆盖 |
| `asmrone-master utils cover <ID>` | 缓存封面到作品目录 |
| `asmrone-master utils vtt2lrc <VTT> [--output LRC]` | WebVTT 转 LRC 字幕 |
| `asmrone-master auth status/login/logout` | 会话状态、强制登录、清除令牌 |
| `asmrone-master doctor [--offline]` | 环境、配置、数据库、代理、连通性诊断 |
| `asmrone-master self show/update/uninstall` | 查看构建信息、升级、卸载（无需配置即可运行） |
| `asmrone-master completion <SHELL>` | 生成 bash/zsh/fish/powershell 补全（无需配置即可运行） |

`review --progress` 接受：`marked`、`listening`、`listened`、`replay`、`postponed`、`none`。

标签相关命令既接受数字 id，也接受标签名，名称存在歧义时会列出候选让你挑选：

```bash
asmrone-master vote cast RJ01685011 添い寝 --down
asmrone-master vote attach RJ01685011 添い寝,耳かき
asmrone-master vote show RJ01685011
```

播放列表命令的 `works` / `drop` 用同一个短名解析逻辑，`--cloud` 时还会查 `[playlist_aliases]`：

```bash
asmrone-master pl works liked --cloud
asmrone-master pl add liked RJ01685011 --push
asmrone-master pl drop liked RJ01685011 --push
asmrone-master pl remove 3 --cloud
```

---

## 存储预算与预估

### 预算配置

`max_storage_bytes` 支持人性化写法，同时接受整数和字符串：

```toml
max_storage_bytes = 0          # 不限制
max_storage_bytes = "10MB"     # 10 * 1024^2
max_storage_bytes = "1.5GB"
max_storage_bytes = "2TB"
max_storage_bytes = "512 KiB"
max_storage_bytes = 1073741824 # 纯字节数
```

支持的写法：

- 裸数字：按字节解释，可带下划线分隔（`1_073_741_824`）
- 单位：`B` / `KB` / `MB` / `GB` / `TB` / `PB`，以及 `KiB` / `MiB` / `GiB` / `TiB` / `PiB` 作为同义别名
- **全部按 1024 进制**，与显示格式一致（`format_bytes` 输出 KiB/MiB/GiB）
- 关闭限制：`0`、`""`、`unlimited`、`none`、`off`

### 检查时机

预算检查**不在下载过程中进行**，而是在文件列表拉取完成后、创建目录之前、任何字节落盘之前完成：

```rust
// 预估体积 → 判断预算 → 超限则直接返回，一个字节都不下载
if let Some(reason) = self.budget_exceeded(local_id, required).await? {
    report.skipped_reason = Some(reason);
    return Ok(report);
}
```

体积来源是 `/api/tracks/{id}` 接口本身返回的 `size` 字段，无需额外的 HEAD 或 Range 请求。

### `--dry-run` 纯预估

`--dry-run` 只拉取元数据与文件列表，**不创建目录、不写数据库、不传输任何字节**：

```bash
$ asmrone-master dl latest --limit 3 --dry-run
RJ01685011: 19 file(s), 344.1 MiB
RJ01685012: 12 file(s), 210.5 MiB
RJ01685013: skipped (already present in storage)

would download 31 file(s) from 2 work(s), 554.6 MiB in total
storage budget: 554.6 MiB of 1.0 GiB used, 470.4 MiB free after this batch
dry run: nothing was downloaded
```

预算超限时，输出会区分「被预算阻塞的作品」和「实际可下载的作品」，避免误导性的 `0 B needed` 提示：

```
RJ01685011: would need 344.1 MiB for 1 file(s), but storage budget exceeded: ...
1 work(s) blocked by the storage budget, needing 344.1 MiB
storage budget: WOULD EXCEED — 800.0 MiB of 1.0 GiB used, this batch needs 344.1 MiB
```

### 续传的零网络预估

`recovery_file` 表持久化了每个文件的 `size`（schema v3）。对于已部分下载的作品，预估直接读本地记录计算剩余体积，**完全不发 tracks 请求**：

```rust
if missing.iter().all(|file| file.size.is_some()) {
    // 尺寸已持久化，零网络请求
    return self.finish_estimate(estimate, missing).await;
}
```

只有全新作品、或来自旧版本（size 为 NULL）的记录才回退到拉取列表。老记录会在真实下载时由 `fill_recovery_sizes()` 回填并写库，此后判断永久免费。

> `--dry-run` 刻意保持**纯只读**，不会回填尺寸——预览不应有副作用。

### 历史尺寸的自愈回填

`total_size` 列是 schema v2 才引入的，因此从 v1 升级而来的库里，那些**更早下载的作品**其 `total_size` 仍是 `0`。如果预算只累加数据库记录值，就会低估真实占用——比如磁盘上已有 6.0 GiB，数据库却只报告 4.4 GiB，于是一个本该被拦下的 1.0 GiB 批次可能被放行。

为此，只要配置了预算，下列命令都会先跑一次 `backfill_work_sizes()`：

| 命令 | 时机 |
|---|---|
| `dl get` / `dl latest` / `dl search` / `dl random` / `dl rec` | 每次预算检查前（每个进程只跑一次） |
| `dl ... --dry-run` | 预估开始前 |
| `library stats` | 统计输出前 |
| `doctor` | 预算检查前 |

回填只针对 `total_size = 0` 且磁盘上确实存在的作品，**纯本地遍历目录，零网络请求**，并且只写一次；一旦填上，后续所有预算判断都直接使用准确值。修复前后对比：

```text
# 修复前：数据库 4.4 GiB，磁盘实际 6.0 GiB，预算被低估 27%
storage budget exceeded: ... budget is 1.0 GiB (used 4.4 GiB)

# 修复后：used 与磁盘一致
storage budget exceeded: ... budget is 1.0 GiB (used 5.7 GiB)
```

`library stats` 仍会单独打印 `recorded:` 行，便于对照「数据库累计值」与「磁盘实际值」。两者的差额可能来自两个方向：尚未回填的历史行（数据库偏小），或同一作品在 `download/` 与 `storage/` 各存一份副本（磁盘偏大，数据库只记一次）。

---

## 播放器

```bash
asmrone-master player RJ01685011          # 播放已入库作品
asmrone-master player 12345678            # 远程 id，按需缓存播放
asmrone-master player --dir ~/Music/asmr  # 播放任意目录
asmrone-master player --dir . --no-cover  # 禁用封面
```

播放器会自动扫描目录中的媒体文件（`.mp3` `.wav` `.m4a` `.flac` `.wma` `.mp4` `.mkv` `.avi` `.wmv`），并配对同名 `.lrc` 歌词；遇到 `.vtt` 会自动转换。

### 按键

| 按键 | 功能 |
|---|---|
| `空格` | 暂停 / 继续 |
| `j` / `→` | 快进 15 秒 |
| `k` / `←` | 快退 15 秒 |
| `l` | 下一曲 |
| `h` | 上一曲 |
| `+` / `=` | 音量 +5% |
| `-` | 音量 −5% |
| `t` / `Tab` | 打开曲目列表浮层 |
| `q` / `Esc` | 退出 |
| `Ctrl-C` | 退出 |

曲目列表浮层中：`↑`/`k` 上移，`↓`/`j` 下移，`Enter`/`空格` 切换播放，`Esc`/`t`/`Tab` 关闭。

### 远程播放

未下载的作品可以边下边播：`RemoteCache` 起一个独立工作线程 + 单线程 Tokio 运行时，用 `mpsc` 串行化下载请求，同时支持下一曲后台预取。缓存文件落在 `cache/` 目录。

---

## 架构说明

单二进制 crate，内部按职责分层，依赖方向严格单向：

```
cli / player  ──►  service  ──►  domain  ◄──  storage
   (表现层)        (编排层)      (纯模型)      (基础设施)
```

| 模块 | 职责 |
|---|---|
| `src/domain` | 纯模型与业务规则：编号互转、文件名清洗、LRC/VTT 解析、过滤规则。**不依赖任何 I/O 库** |
| `src/storage` | SQLite 仓储、配置解析、目录布局、文件管理 |
| `src/service` | HTTP 传输、API 客户端、认证、下载器、云端同步 |
| `src/player` | Ratatui 界面、rodio 音频引擎、曲目扫描、远程缓存 |
| `src/cli` | clap 命令定义与轻量处理函数 |

关键设计约束：

- **禁止 `.unwrap()`** 于生产路径，只用 `?` 传播；仅允许 `.expect("不变量原因")`
- **不跨 `.await` 持有 `std::sync` 锁**
- **参数化 SQL**，事务内不做 HTTP 调用
- **Schema 只前向迁移**，用 `PRAGMA user_version` 管理版本

### 数据库

当前 schema 版本 **v3**：

| 版本 | 变更 |
|---|---|
| v1 | 初始表结构：`asmr`、`tag`、`asmrs2tags`、`voice_actor`、`asmrs2vas`、`playlist`、`playlist_work`、`recovery_file`、`history` |
| v2 | `asmr.total_size` — 记录作品磁盘占用，用于预算计算 |
| v3 | `recovery_file.size` — 持久化文件尺寸，实现零网络续传预估 |

迁移策略：先无条件执行全幂等的 `CREATE TABLE IF NOT EXISTS`，再补缺失列，兼容 v1/v2 老库。

> `history` 表随 v1 一起创建，用于兼容旧版 Python 项目的数据库结构。当前版本不读写它——下载与收听状态都记录在 `asmr` 表中，因此该表保持为空，可以安全忽略。

### 编号空间

`RJ` / `VJ` / `BJ` 三个编号族映射到统一整数空间，避免与本地 id 冲突：

```
RJ123456  →  123456
VJ123456  →  123456 + 300_000_000
BJ123456  →  123456 + 400_000_000
```

---

## 开发

### 验证门禁

提交前应全部通过：

```bash
cargo check --all-targets
cargo test
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt -- --check
```

### 测试

138 个单元测试，覆盖领域规则、解析器、状态转换、数据库迁移、补全候选值与补全脚本覆盖度：

```bash
cargo test                    # 全部
cargo test storage::db::      # 单个模块
cargo test cli::tests         # 补全候选值与参数校验
```

测试全部离线运行，不依赖真实网络或外部服务。

### 调试

用 `ASMRONE_HOME` 指向临时目录可做隔离实验，不影响真实数据：

```bash
ASMRONE_HOME=/tmp/asmrone-test ./target/debug/asmrone-master doctor
```

日志通过 `tracing` 输出到 stderr，用 `RUST_LOG` 控制级别：

```bash
RUST_LOG=debug asmrone-master dl get RJ01685011
```

### 代码规范

详细的分层、错误处理、异步与测试约定见 [AGENTS.md](AGENTS.md)。

---

## 已知限制

- **guest 账号受限**：`vote cast` / `vote attach` 需要真实账号，服务端会返回 `guestCanNotVote`
- **压缩包导出**：原项目的 `view zip` 功能依赖 zip 库，暂未实现
- **播放器需要 TTY**：非交互环境（管道、重定向）会给出明确提示而非底层报错
- **`library remove` 不可撤销**：加 `--files` 会直接删除磁盘目录，请先用 `--dry-run` 确认

---

## 许可

MIT