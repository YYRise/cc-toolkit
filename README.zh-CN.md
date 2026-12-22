# cc-toolkit

[English](README.md) | 简体中文

`cck` 是给 Claude Code 用户的小工具集：

- `cck sessions` 用来浏览、搜索、恢复和删除 `/resume` 里列出的本地对话，可以跨所有项目，也能搜到每条消息的内容。Claude Code 自己的 `/resume` 不能删除对话，`claude purge` 则是按整个项目删。
- `cck tasks` 列出 Claude Code 在后台跑着的东西：后台会话（`claude --bg`），以及会话里启动的后台命令（dev server、watch 之类），可以进入、停止或移除。

![cck sessions：按项目分组浏览会话，按标题筛选，搜索消息内容，按大小排序](docs/images/demo-zh.gif)

> 非官方社区工具，与 Anthropic 无关。它读取 Claude Code 的本地数据文件，这些文件的格式属于内部实现，可能随版本变化。

## 功能

- **模糊搜索界面**：输入即可搜索标题、ID 和项目名；右侧预览栏显示光标所在会话的前几轮对话。Enter 在会话原来的目录里恢复它，会话正在运行时切换到它所在的 tmux 窗格或 iTerm / Terminal 标签；Ctrl-V 在新的 iTerm 标签中打开（在 tmux 里是新窗口）；Ctrl-X 删除（Tab 可以多选）；Ctrl-S 按大小排序，找出最占空间的会话；Ctrl-O 收藏，收藏的会话排在最上面；Ctrl-R 给光标所在的会话改名；Ctrl-E 把会话导出成 Markdown。
- **全文搜索**：按 Ctrl-T 切换到搜对话内容，在所有会话里搜你和 Claude 说过的话，每条命中显示匹配的那一段。
- **编号菜单**（`--menu`）：按编号或范围选择（`3 5 10-12`），`/关键词` 过滤，任何终端都能用。
- **所有项目一起看**（`--all-projects`）：按项目分组，最近活跃的项目排在前面，组标题显示项目的真实目录。
- **清理倒计时**：Claude Code 会自动删除超过 `cleanupPeriodDays`（默认 30 天）没有活动的会话。预览栏显示每个会话大约还剩几天，列表里剩 7 天以内的会话标题后标 `⌛3天`，方便及时继续或导出。
- **默认安全**：运行中的会话会标出来，并且不会被删除；每次删除前都列出清单并询问 `[y/N]`（默认"否"）；输出被管道接走时不会删除任何东西。
- **后台任务**（`cck tasks`）：后台会话显示状态，阻塞的排在最前，并写明在等你做什么；后台命令显示属于哪个会话和实时输出，会话退出后还在跑的孤儿进程也能找出来。
- **Claude Code 插件**：直接跟 Claude 说"找一下上次讨论 X 的会话"，它会按内容搜索并帮你打开；新开会话时提醒快被自动清理的收藏。见"在 Claude Code 里使用"。
- **中英文界面**（包括 `--help`）：跟随系统语言，也可以用 `--lang` 切换。
- macOS 和 Linux 上都是单个自包含的二进制，没有运行时依赖。加载 150 个会话（1.6 GB 记录）不到 1 秒。

## 安装

**Homebrew**（macOS / Linux）：

```sh
brew install yyrise/tap/cck
```

**Cargo**（需要 Rust 1.91+）：

```sh
cargo install --locked cck
```

**cargo-binstall**（下载下面的预编译二进制，不用编译）：

```sh
cargo binstall cck
```

**预编译二进制**（macOS / Linux，x86_64 / arm64）：从 [Releases](https://github.com/YYRise/cc-toolkit/releases) 下载对应平台的压缩包，然后把 `cck` 放到 `PATH` 里：

```sh
tar -xzf cck-*.tar.gz
mv cck-*/cck ~/.local/bin/  # 或 /usr/local/bin
```

**Shell 补全**（可选）：运行所用 shell 的那一行，新开的终端里生效。zsh 需要 `.zshrc` 里已调用 `compinit`（oh-my-zsh 等框架会调用）。`cck completions elvish` 和 `cck completions powershell` 也能生成这两种 shell 的脚本，按所用 shell 加载补全脚本的方式加载即可。

```sh
echo 'eval "$(cck completions zsh)"' >> ~/.zshrc     # zsh
echo 'eval "$(cck completions bash)"' >> ~/.bashrc   # bash
echo 'cck completions fish | source' > ~/.config/fish/completions/cck.fish  # fish
```

**Shell 集成**（可选）：程序改不了所在 shell 的当前目录，所以从 `cck s` 的列表恢复会话、退出 Claude 后，shell 回到运行 `cck` 时的目录。加上下面这一行，就会停在该会话的目录。运行所用 shell 的那一行，新开的终端里生效。

```sh
echo 'eval "$(cck init zsh)"' >> ~/.zshrc                    # zsh
echo 'eval "$(cck init bash)"' >> ~/.bashrc                  # bash
echo 'cck init fish | source' >> ~/.config/fish/config.fish  # fish（3.1 及以上）
```

它定义一个名为 `cck` 的 shell 函数，用 `mktemp` 建一个临时文件（`CCK_CD_FILE`）再运行真正的 cck。只有在当前终端里恢复（Enter）或分叉（Ctrl-F）会话时，cck 才在启动 `claude` 前把会话目录写进这个文件；Claude 退出后，函数 `cd` 过去。切到运行中的会话、在新标签打开、接入后台会话、复制命令都不会改变目录。不加这一行，cck 的行为和以前一样。

## 用法

```sh
cck sessions            # 当前目录对应项目的会话（简写：cck s）
cck s -a                # 所有项目，按项目分组
cck s -m                # 用编号菜单代替模糊搜索界面
cck s -l                # 只打印列表就退出（输出不是终端时默认就是这样）
cck s --open <ID>       # 进入会话，不用界面（见下文"在 Claude Code 里使用"）
cck s --rename <ID> <名称>  # 给会话改名，和 /rename 一样（见下文"改名"）
cck s --renew <ID>...   # 给会话续期，重新计算清理倒计时（见下文"续期"）
cck s --due --fav --renew  # 给所有快被清理的收藏续期
cck s --search "KMS 加密" -a  # 按对话内容搜索并打印结果
cck s -l --json         # 以 JSON 输出（--search 也可以加）
cck s --since 3d --fav  # 只列出同时满足所有条件的会话（见下文"过滤"）
cck s --export <ID>...  # 把会话导出成 Markdown，放进 ./cck-export（--to DIR 换目录）
cck --lang en s         # 这次用英文界面（zh 或 en）
cck -v                  # 版本号
```

界面顶部的一行显示常用的按键：`Enter 恢复  Ctrl-V 新标签  Ctrl-T 搜内容  Ctrl-O 收藏  Ctrl-R 改名  Tab 多选  Ctrl-X 删除  ?/F1 帮助  Esc 退出`（搜内容模式下，Ctrl-T 一项写"搜标题"）。其余按键和搜索语法在帮助页里：搜索框为空时按 `?`（有字时 `?` 是搜索字符），或随时按 F1、Ctrl-H。帮助页整屏显示，用 ↑ ↓、j/k、PgUp/PgDn、空格、g/G、Home/End 滚动；按 q 或 Esc 回到列表，搜索词、光标所在的会话和搜标题 / 搜内容模式都保持不变（选中的行不保留）。Ctrl-H 不再删除字符，删除用退格键，和以前一样（退格键发 Ctrl-H 的终端会因此打开帮助页）。

模糊搜索界面的按键：

| 按键 | 作用 |
|---|---|
| 直接输入 | 过滤（模糊匹配；词前加 `'` 表示精确匹配，例如 `'redis`） |
| ↑ ↓ | 移动 |
| Enter | 恢复光标所在的会话：在会话原来的目录里运行 `claude --resume <id>`；会话正在运行时切换到它所在的 tmux 窗格或 iTerm / Terminal 标签。**有选中的行时，Enter 改为删除选中的行**，和 Ctrl-X 一样先列出清单再询问 |
| Ctrl-V | 在新的 iTerm 标签中打开光标所在的会话（在 tmux 里是新窗口），列表保留，可以接着打开下一个（iTerm 的 Option 键设为 Esc+ 时也可以用 Alt-Enter） |
| Ctrl-F | 分叉恢复（`--fork-session`）：生成新的会话 ID，原会话保持不变 |
| Ctrl-Y | 把恢复命令（`cd <目录> && claude --resume <id>`）复制到剪贴板 |
| Ctrl-T | 在"搜标题"和"搜对话内容"之间切换；搜内容时每个词都是精确匹配，不能用隐藏标签（`is:fav`、`p:` 等） |
| Ctrl-S | 在"按时间"和"按大小"排序之间切换（只在搜标题时可用）；按大小时所有项目的会话排成一列，最大的在前，残留（只剩其他数据的会话，见下文"删除哪些数据"一节）也列在其中 |
| Ctrl-O | 收藏 / 取消收藏选中的会话（没有选中时是光标所在的那一个） |
| Ctrl-R | 给光标所在的会话改名：搜索行变成改名行，里面是当前标题，回车保存，Esc 或留空取消，见下文"改名" |
| Alt-R | 给选中的会话续期（没选就是光标所在的）：重新计算 Claude Code 的清理倒计时，会话内容不变，见下文"续期"。需要终端的 Option 键发送 Esc+（iTerm 默认不是），和 Alt-Enter 一样 |
| Ctrl-E | 把选中的会话（没有选中时是光标所在的那一个）导出成 Markdown，放进当前目录下的 `cck-export/`，见下文"导出" |
| Tab | 选中 / 取消选中（可多选） |
| Ctrl-L | 区间选择：在起点行按一次（行首出现 ◆），移到终点行再按一次，两者之间的行全部选中。已选中的行保持选中，项目标题行会跳过。改搜索词后起点作废 |
| Shift-↑ Shift-↓ | 和文件管理器一样：从第一次按下的行起，选中到光标所在行；反方向按会收回，越过起点就往另一边选。之前用 Tab、Ctrl-L、Ctrl-A 选中的行不受影响 |
| Alt-↑ Alt-↓ | 滚动预览栏（skim 原来用 Shift-↑ / Shift-↓） |
| Ctrl-A | 全选列表里显示的行；已经全选时取消全选，部分选中时反选。全选前先过滤缩小范围：列出所有项目（`-a`）时，搜标题输入 `'shop-api`，会留下标题或项目路径里含 shop-api 的所有会话，shop-api-v2 这样的项目也在内；不加 `'` 的模糊匹配还会带上不太相关的标题。确认删除前，先看清 Ctrl-X 列出的清单 |
| Ctrl-X | 删除选中的会话和残留；没有选中任何一行时，删除光标所在的那一个（会先确认；一次删 10 项及以上，或其中有收藏时，要输入数量） |
| ? F1 Ctrl-H | 帮助页（`?` 只在搜索框为空时打开） |
| Esc | 退出（Ctrl-D、Ctrl-G 也可以） |

"大小"是删除这个会话能释放的空间：对话记录加上它的工具输出、子代理记录和文件快照，预览栏会分别列出。顶部显示列表里所有会话的总占用。

**收藏**的会话在按时间排序时单独成组，排在最上面，标题前有 ★；输入 `'is:fav` 可以只看收藏（见"过滤"）。收藏列表存在 `~/.local/share/cck/favorites.json`（设置了 `XDG_DATA_HOME` 时放在它下面），cck 不会为此改动 `~/.claude`。注意：收藏只是标记，Claude Code 仍会按 `cleanupPeriodDays`（默认 30 天）自动删除不活跃的会话，收藏的也一样；预览栏会显示大约还剩几天。想长期保留，在 `~/.claude/settings.json` 里把 `cleanupPeriodDays` 调大，如 `3650`。

### 过滤

`cck s` 的参数会在打开界面之前先缩小会话范围，`-m`、`-l`、`--json`、`--search` 同样适用（搜索时只读通过过滤的会话）。给了多个参数就要同时满足。界面顶部会显示当前的过滤条件；Ctrl-T 搜内容用的也是过滤后的这批会话。这些参数不能和 `--open`、`--rename`、`--export` 一起用；和 `--renew` 一起用时，用来圈定要续期的会话。

| 参数 | 保留 |
|---|---|
| `--project <文字>` | 项目路径含这段文字的会话，不分大小写；隐含 `-a` |
| `--since <时间>` / `--before <时间>` | 最后修改时间不早于 / 早于这个时间：`<N>h`、`<N>d`、`<N>w` 之前，或日期 `YYYY-MM-DD`（当地零点） |
| `--fav` / `--running` | 收藏的 / 运行中的会话 |
| `--due` | Claude Code 可能在 7 天内清理的会话（带 ⌛ 的） |
| `--branch <文字>` | git 分支（取记录里最后一个）含这段文字的会话，不分大小写 |

```sh
cck s -l --since 3d                 # 最近三天动过的会话
cck s --json --fav --due            # 快被清理的收藏
cck s --search "kms" --project shop # 只在一个项目里搜索
```

在界面里搜标题时，每一行还带有看不见的标签，可以和别的词一起输入；词前加 `'` 表示精确匹配，`!` 表示排除，`|` 表示"或"：

| 标签 | 含义 |
|---|---|
| `is:fav` | 收藏 |
| `is:run` | 运行中 |
| `is:due` | 7 天内可能被清理 |
| `p:<名称>` | 项目目录名（项目列里显示的） |
| `b:<分支>` | git 分支（记录里有时才有） |

例：`'is:fav`、`!is:run`、`'is:due | 'is:fav`、`'p:shop 'b:main redis`。两种界面语言下标签都是这几个英文词；搜内容模式不用标签。

**改名**（Ctrl-R，或 `cck s --rename <ID> <名称>`，ID 可以只给开头几位）和 Claude Code 的 `/rename` 一样给会话换标题：在这个会话对话记录的末尾追加一行 `custom-title`，已有内容一律不动（记录最后一行写了一半时，先补一个换行）。名称会合并成一行（连续空白变成一个空格）、去掉首尾空白、最多保留 200 个字符；名称为空就取消。在界面里，搜索行变成改名行（提示符 `新名字>`），一开始是当前标题，输入时列表原样不动；回车保存，Esc 取消，然后回到原来的界面，光标仍在这个会话上，搜索词不变。改名期间其他按键都不起作用。**正在运行的会话不能改**：Claude Code 把标题存在内存里，隔一段时间就会再写一遍，会把旧标题写回去，所以请在那个会话里用 `/rename`。写入对话记录也会更新它的修改时间，所以这个会话会排到列表最上面，清理倒计时也重新计算。

**续期**（Alt-R，或 `cck s --renew [ID...]`）重新计算会话的清理倒计时，不动里面的内容。Claude Code 会删除最后修改时间早于 `cleanupPeriodDays` 的对话记录，cck 的倒计时也从同一个时间算起，也就是会话 `.jsonl` 文件的修改时间；续期就是把它改成现在。文件以只读方式打开，不写入任何字节，对话内容和文件大小都不变；会话会排到列表最上面，⌛ 标记消失。在界面里，Alt-R 给 Tab 选中的会话续期，没选就是光标所在的，不用确认（它不改任何要紧的东西），列表上方显示 `已续期 N 个会话`；搜索词、模式和光标位置都保持不变。Alt-R 需要终端的 Option 键发送 Esc+（iTerm 默认不是；Terminal.app 里是"将 Option 键用作 Meta 键"）。正在运行的会话也可以续期：Claude Code 本来就一直在写它的对话记录。在命令行，`cck s --renew <ID>...` 给这些会话续期（ID 可以只给开头几位），`cck s --due --fav --renew` 给过滤条件保留的全部会话续期；每个会话打印一行，最后是总数。不给 ID 也不给过滤参数时会拒绝，只有 `-a` 也不算过滤参数，所以敲错一条命令不会把所有会话都续期。启动提醒里提到快被清理的收藏时，会带上这条命令。

**导出**（Ctrl-E，或 `cck s --export <ID>...`，ID 可以只给开头几位）每个会话写一个 Markdown 文件：开头是标题、ID、项目、时间和恢复命令，后面按顺序是你输入的内容和 Claude 的回复。不含工具调用、工具输出和思考过程，也去掉了 Claude Code 加在你消息里的包装内容（系统提醒、斜杠命令回显等）；Claude 的回复原样保留。Claude Code 压缩上下文时写的摘要也保留，默认折叠。文件名是 `<开始日期>-<标题>-<ID 开头>.md`，同一个会话再导出会覆盖原文件。文件只有你自己能读（权限 600）。cck 新建 `cck-export/` 时会在里面放一个 `.gitignore`：对话里可能有密钥，这个目录又可能就在某个仓库里；要提交就删掉它。导出不会改动 Claude Code 的任何文件。

恢复时 `cck` 进程会直接换成 `claude`，Claude Code 退出后就回到你的 shell。会话原来的目录已经不存在时，在当前目录恢复。会话正在运行时不会再恢复一份（两个进程会同时写同一个会话记录）：

- 在 tmux 里运行的：切到它所在的窗格。cck 和它在同一个 tmux 服务器里时，切换的是 cck 所在的客户端；否则切换正在显示那个 tmux 会话的客户端，并把这个客户端所在的 iTerm 或 Terminal 标签提到前面。没有客户端在显示它时，在当前终端接入（`tmux attach-session`）；cck 自己在另一个 tmux 服务器里时，接入会嵌套，改为给出命令，让你在 tmux 外运行。
- 在 iTerm 或 Terminal 里打开的：切换到它所在的标签（按进程的终端设备匹配）。
- 后台会话（`claude --bg`）：改为接入（`claude attach`）。
- 找不到它所在的标签（其他终端软件、socket 不在默认位置的 tmux 服务器等）：先说明情况，再问是否仍在这里恢复，默认不恢复。想让两边互不影响，用 Ctrl-F。

全文搜索只搜你输入的消息和 Claude 的回复，不搜工具输出。按子串精确匹配（查询里没有大写字母时不区分大小写）；输入多个词时，每个词都要出现。

### 在 Claude Code 里使用

装好 `cck` 后再装插件，就可以直接跟 Claude 说"找一下上次讨论 X 的会话""打开那个会话"：

```
/plugin install cck --marketplace YYRise/cc-toolkit
```

Claude Code 2.1.275 之前的版本分两步：`/plugin marketplace add YYRise/cc-toolkit`，再 `/plugin install cck@cc-toolkit`。

插件包含两部分：

- **skill**：Claude 用 `cck s --search "<词>" -a --json` 按内容找、用 `cck s -l -a --json` 按标题和时间找；有多个候选时弹出选项框让你用方向键选（超过 4 个先列表格），再用 `cck s --open <ID>` 进去。它不会自己删除会话，也不会自己改 `~/.claude` 里的文件；`--rename` 会写对话记录，所以 Claude Code 会先问你，skill 也只在你要求改名时才用它。
- **启动提醒**：每次新开会话时检查一次。有收藏的会话 7 天内会被 `cleanupPeriodDays` 清理，或者有后台命令所属的会话已经退出、命令还在运行，就显示一行提醒；没有就什么都不显示。

`cck s --open <ID>`（ID 给开头几位即可）按会话的状态决定怎么进去：

| 会话的状态 | `--open` 的做法 |
|---|---|
| 正在运行 | 切换到它所在的 tmux 窗格或 iTerm / Terminal 标签（没有终端在显示它所在的 tmux 会话时，在新标签中接入）；找不到就报错退出，不会再打开一份 |
| 后台运行 | 在新的 iTerm 标签或 tmux 窗口中 `claude attach` |
| 没在运行，属于当前目录 | 在 tmux 或 iTerm 里的 Claude Code 中，输入框为空时直接向当前标签键入 `/resume <id>`，本轮回复结束后原地切换（加 `--new-tab` 改为开新标签）；否则输出并复制 `/resume <id>`，由你自己输入 |
| 没在运行，属于别的目录 | 在新的 iTerm 标签或 tmux 窗口中 `cd <目录> && claude --resume <id>` |

Claude Code 的 `/resume` 只能切到当前目录的会话，别的目录的会话只能在新终端里打开，所以有后两种区别。键入只发给运行这条命令的 `claude` 进程所在的窗格或标签（按终端设备匹配），内容只有 `/resume` 加从磁盘读到的完整会话 ID；输入框里有字、或有任何一步拿不准，就不键入。iTerm 里输入框的灰色建议也算有字。目标是当前会话时只会提示。需要 0.2.0 之后的版本。新标签开在 cck 旁边：在 tmux 里是 cck 所在会话的新窗口，在 iTerm 里是新标签；其他情况（Terminal 无法用脚本打开标签）命令会复制到剪贴板并打印出来。如果 macOS 询问是否允许控制 iTerm 或 Terminal，选允许。

skill 的 `allowed-tools` 只放行三种只读写法：`cck s --json --search`、`cck s --json -l` 和 `cck s --open`，只在这个 skill 用到时不用每次确认，不需要改 `settings.json`。导出（`--export`）不在其中：它会把完整对话写到磁盘上，所以 Claude Code 会先问你。删除只能在界面里按 Ctrl-X（或选中后按 Enter）并确认。用 `claude -p` 非交互运行时，还要放行 skill 本身（`--allowedTools "Skill(cck:cck)"`）。

![全文搜索：每条命中显示所在会话、说话的一方和匹配的文字](docs/images/content-zh.png)

编号菜单的输入：`3 5 7` 或 `10-15` 删除，`n` / `p` 翻页，`/关键词` 过滤，`/` 清除过滤，`q` 退出。

`cck s -a -l` 的输出：

```
所有项目   共 11 个会话，4 个项目（按项目分组，最近活跃的项目在前） · 占用 31.3M

  修改时间       大小  ID        标题
  ── ~/code/shop-api · 4 个会话 ──
  12-07 11:27    409K  6513270e  订单接口加幂等键  ● 运行中
  12-07 10:04    2.6M  d23f0824  Redis 分布式锁超时排查
  12-07 06:39   14.2M  9531985d  支付回调签名校验
  ── ~/notes · 2 个会话 ──
  12-07 08:19    204K  a170b338  门限签名学习笔记
```

截图和示例里的会话都是虚构的。

## 后台任务

```sh
cck tasks               # 后台会话和后台命令（简写：cck t）
cck t -l                # 只打印列表就退出
```

![cck tasks：后台会话和后台命令，右侧预览一个在等你处理的会话](docs/images/tasks-zh.png)

| 按键 | 后台会话 | 后台命令 |
|---|---|---|
| Enter | 进入（`claude attach <id>`） | 跟踪输出（`tail -f`） |
| Ctrl-X | 还在运行就停止（`claude stop`，对话保留），已退出就从列表移除（`claude rm`） | 结束它和它启动的子进程（先 SIGTERM，3 秒后还在就 SIGKILL） |
| Ctrl-Y | 复制 `claude attach` 命令 | 复制 `tail -f` 命令 |
| Ctrl-R | 刷新 | 刷新 |

Tab 可以多选，Ctrl-L 和 Shift-↑ / Shift-↓ 选一段，和会话列表一样；按 Ctrl-X 后先列出要做的操作，再询问 `[y/N]`。

- **后台会话**读自 `~/.claude/jobs/<id>/state.json`。`●` 表示进程还在运行，`○` 表示已退出。阻塞的排在最前；预览栏显示它在等你做什么、建议回复、最初的任务和最近动态。
- **后台命令**从进程表里找：Claude Code 用一层 shell 包装运行每条命令，输出写进 `tasks/<id>.output` 文件，预览栏显示这个文件的末尾。所属会话已经退出的标为"孤儿"。cck 只会给带这层包装的进程发信号，而且发之前会再核对一次 PID 是否还是同一个进程（PID 会被复用）。

## 删除哪些数据

会话 `<id>` 所属项目存放在 `~/.claude/projects/<project>/` 下时，会删除：

| 路径 | 内容 |
|---|---|
| `projects/<project>/<id>.jsonl` | 对话记录 |
| `projects/<project>/<id>/` | 保存的工具输出和子代理记录 |
| `session-env/<id>` | 会话环境 |
| `file-history/<id>` | 用于回退编辑的文件快照 |
| `tasks/<id>` | 任务数据（如果有） |

删除后无法恢复。输入历史（`~/.claude/history.jsonl`）不受影响，确认清单末尾也会提醒。

**确认**：按 Ctrl-X 后先列出要删除的内容，再询问，例如「删除 3 个会话（共 12M）？无法恢复 [y/N]」。一次删 10 项及以上、其中有收藏，或收藏文件读不了（这时不知道哪些是收藏）时，只按 y 不行，要输入数量（如 `12`）；输错或直接回车都算取消。同样，按 Ctrl-O 一次取消 2 个及以上收藏前，会先列出这些会话再询问，默认不取消。

**残留**指对话记录已经不在了（手动删掉，或被 Claude Code 自己的定期清理删掉），上表其余路径却还留着的会话。残留无法恢复。可以在这些地方看到：

- **模糊搜索界面，按大小排序（Ctrl-S）**：残留和会话按占用空间混排，标「残留」；按时间排序时，表头只显示数量。
  - 预览栏说明为什么是残留，列出剩下的每个路径及大小，并显示第一句输入。
  - 标题取输入历史里这个会话的第一句输入，找不到就显示「（没有对话记录）」（输入历史只读前 64 MiB）。
  - 所属项目取 `projects/<project>/` 下存放它数据的目录，没有就用输入历史里记的项目；都没有的显示「项目未知」，只在 `-a` 下出现。
- **`cck s -l`**：在会话列表后面列出。
- **`cck s --json`**：多一个 `leftovers` 数组，每项有 `id`、`project`、`dir`、`modified`、`size`、`parts`。不含第一句输入：插件会把这份 JSON 送进模型上下文，而残留常常是对话记录被特意删掉的会话。出于同样的原因，`cck s -l` 只在终端里显示第一句输入；输出被管道接走或重定向时，残留的标题一律是「（输出不是终端，不显示第一句输入）」。有项目目录读不了时，JSON 里的 `leftovers` 为空，另有 `leftovers_unreadable` 写明是哪个目录。

删除残留：用 Tab 选中（Ctrl-A 选中显示的所有行）后按 Ctrl-X，确认清单里有单独的「残留」一节。残留只在被选中时才删：删除会话只删它自己的上述路径，不会顺带清理其他会话的残留。

运行中的会话不算残留，最近一天内有改动的也不算（刚启动的会话可能还没写出对话记录）。软链接的项目目录里的对话记录也会算上。`projects/` 或任何一个项目目录读不了，或者是指向不存在目标的软链接（比如指向没挂载的磁盘）时，一个残留都不报，因为对话记录可能还在里面；模糊搜索界面的表头和 `cck s -l` 的末尾会提示。真正删除前会逐个重新查找，残留按整体处理：列出时的路径里只要有一个不再符合条件，就全部保留。

安全规则：
- 如果有存活的 Claude Code 进程正在使用某个会话，就跳过它。判断依据是 `~/.claude/sessions/<pid>.json`，真正删除前还会再查一次。
- 如果会话的对话记录在列出之后大小或修改时间变了（比如期间又继续过），也跳过它。
- 只接受直接位于 `projects/<project>/` 下、名字是会话 UUID 的文件。
- 软链接只删除链接本身，不会跟进去删除目标。

## 配置

| 环境变量 | 作用 |
|---|---|
| `CLAUDE_CONFIG_DIR` | Claude Code 数据目录（默认 `~/.claude`），与 Claude Code 自身一致 |
| `CCK_LANG` | 强制指定界面语言：`zh` 或 `en` |
| `CCK_CLAUDE` | cck 用来恢复、attach、停止和移除的 `claude` 命令（默认 `claude`） |

命令行参数 `--lang zh|en` 优先于 `CCK_LANG`，只对当次运行有效。两者都没有设置时，依次读取 `LC_ALL`、`LC_MESSAGES`、`LANG` 来确定语言（macOS 上最后还会读系统语言列表）：以 `zh` 开头显示中文，其他情况显示英文。

## 兼容性

已在 macOS（arm64）和 Linux（Debian 12，arm64）上配合 Claude Code 2.1 测试。Linux 上配合 tmux（3.0 或更新版本）使用时，可以切到运行中的会话、在新窗口中打开；不在 tmux 里时，命令会复制到剪贴板。如果 Claude Code 更新后改变了数据格式，标题可能退回显示第一条消息；读不了的会话仍会列出来。发现问题欢迎提 issue。

## 规划

`cck` 计划逐步扩展成一组 Claude Code 工具，统一用 `cck <工具名>` 调用。欢迎提想法和 PR。

## 许可证

[MIT](LICENSE)
