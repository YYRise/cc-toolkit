# 发版

推 tag 只会生成草稿 Release。在网页上点 Publish 才算真正发布：之后 crates.io 由 `publish.yml` 上传，Homebrew 由 tap 仓库自己更新。

```
推 tag vX.Y.Z
  └─ release.yml：check → 构建 4 个平台 → 草稿 Release（8 个文件 + 自动生成的说明）
你在 Releases 页面改好说明，点 Publish release          ← 人工关口
  ├─ publish.yml：package（编译校验，没有 token）→ crates-io（release 环境，只上传）
  └─ homebrew-tap 的 Update cck：每 6 小时检查一次 → 在 macOS、Linux 上安装并测试 → 提交 formula
```

## 每次发版

1. 在 main 上改两处版本号：`Cargo.toml` 的 `version`，以及插件 `plugin/.claude-plugin/plugin.json` 的 `version`，两处写成同一个版本。跑一次 `cargo build`，让 `Cargo.lock` 跟着更新，然后一起提交。

   插件的版本号也要改：Claude Code 按版本号保存已安装的插件，版本号不变，已经装了插件的人可能拿不到新的说明和 hook。
2. 推送 main，等 CI 通过。
3. 打 tag 并推送：

   ```sh
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

   `release.yml` 的 check 会核对三件事：
   - tag 必须等于 `v` 加上 `Cargo.toml` 里的版本号；
   - 插件的版本号必须和 `Cargo.toml` 的相同；
   - 这个提交必须已经在 main 上。

   任何一条不满足都不会构建。
4. 等 `release.yml` 跑完，Releases 页面会出现一个草稿，带 4 个压缩包和各自的 `.sha256`。草稿只有仓库协作者看得到：crates.io、Homebrew 和 `cargo binstall` 这时都还拿不到新版本。
5. 打开草稿，改好发布说明，点 **Publish release**。
6. `publish.yml` 把 crate 发到 crates.io。
7. Homebrew 最晚 6 小时后更新。想马上更新，到 homebrew-tap 的 Actions → Update cck → Run workflow。

## 一次性配置（网页上操作）

下面的按钮名称以 GitHub 和 crates.io 页面上的实际文字为准。

### crates.io：新建 CI 专用的 token

在 <https://crates.io/settings/tokens> 点 New Token：

- Name：`cc-toolkit release CI`
- Expiration：选一个到期日（比如 1 年），**把这个日期记进日历**，到期前换新的。
- Scopes：只勾 `publish-update`。cck 已经存在，不需要 `publish-new`；也不要勾 `yank` 和 `change-owners`。
- Crates：填 `cck`

生成后马上填进下一步的 environment secret。页面关掉后就再也看不到这个 token 了。不要把它贴到任何别的地方。

### GitHub：cc-toolkit 仓库

1. **release 环境**：Settings → Environments → New environment，名字填 `release`。
   - Deployment branches and tags：选 Selected branches and tags → Add deployment branch or tag rule → Ref type 选 **Tag**，Name pattern 填 `v*`。
   - Environment secrets → Add environment secret：Name 填 `CARGO_REGISTRY_TOKEN`，Value 填上一步的 token。

   不要放进 Repository secrets。那样仓库里任何 workflow 都读得到，而放在环境里，只有引用 `release` 环境、并且由 `v*` tag 触发的 job 才读得到。

   Required reviewers 不用开：人工关口已经由"点 Publish"承担了。
2. **tag 规则集**：Settings → Rules → Rulesets → New ruleset → New tag ruleset。
   - Ruleset name 填 `release tags`，Enforcement status 选 Active。
   - Bypass list：添加 Repository admin。你本人推 tag 不受影响。
   - Target tags：Include by pattern，填 `v*`。
   - 勾选 Restrict creations、Restrict updates、Restrict deletions。
3. **不可变 Release**：Settings → General → Releases，开启 release immutability。只对开启以后发布的 Release 生效：发布后文件和 tag 都不能再改，说明文字仍然可以编辑。

### GitHub：homebrew-tap 仓库

- 把 `.github/workflows/update-cck.yml`、`scripts/cck-formula.sh` 和 `.github/dependabot.yml` 推到 main。
- workflow 里已经声明了 `contents: write`，一般不用改设置。如果 commit 那一步推送时报 403，到 tap 的 Settings → Actions → General → Workflow permissions，选 Read and write permissions。
- 公开仓库连续 60 天没有提交时，GitHub 会停用定时任务。停用后要到 Actions → Update cck 手动重新启用。只要每两个月内发一次版就不会停，因为每次更新 formula 都是一次提交。

### 本机钥匙串里的 token

0.1.7 用的 token 还在钥匙串里，留不留由你决定：

- **保留**：CI 出问题时还能在本机手动发布。代价是多了一个长期凭据。
- **不留**：到 <https://crates.io/settings/tokens> 吊销它，再运行 `cargo logout --registry crates-io` 清掉钥匙串里的那份。

## 第一次发版时要盯的地方

- [ ] 推 tag 之前：release 环境、secret、tag 规则集都已经配好，tap 的 workflow 已经在 tap 的 main 上。
- [ ] `release.yml`：check 通过，4 个 build 都成功，release job 建出草稿，Assets 里有 8 个文件。
- [ ] 点 Publish 之前：crates.io 上还没有新版本，`cargo binstall` 和 `brew` 也拿不到新版本。这说明草稿确实没有对外。
- [ ] 点 Publish 后，`publish.yml` 开始运行：
  - package 通过；
  - crates-io job 下面能看到一条部署到 `release` 环境的记录。如果报错说不允许部署到 release，就是环境的 tag 规则没匹配上：检查 Ref type 是不是 Tag、pattern 是不是 `v*`。
- [ ] crates-io job 成功后，<https://crates.io/crates/cck> 显示新版本。
- [ ] tap：Actions → Update cck → Run workflow。依次是：
  - check 发现新版本；
  - test 在 macOS、Linux 上都通过；
  - commit 推送一条提交，标题为 `cck X.Y.Z`。
- [ ] 本机验证这三条，都要装上新版本：
  - `brew update && brew upgrade cck`
  - `cargo install --locked cck`
  - `cargo binstall cck`（binstall 的配置从这一版起才生效）
- [ ] 如果开了不可变 Release，Release 页面上会显示 Immutable 标记。

## 出错时怎么补救

- **构建失败，或者草稿有问题**：草稿还没发布，对外没有任何影响。
  - 小问题直接 Re-run failed jobs，release job 会替换草稿里的文件。
  - 要改代码的话，先删掉草稿和 tag：

    ```sh
    gh release delete vX.Y.Z --yes
    git push origin :refs/tags/vX.Y.Z
    git tag -d vX.Y.Z
    ```

    修好后重新打 tag。tag 规则集允许管理员绕过，所以这几条命令能执行。
- **crates.io 发布失败**（比如 token 过期、被吊销或权限不对）：这时 Release 已经公开，但 crates.io 上还没有这个版本。有两种补法：
  - 新建一个 token，替换 release 环境里的 secret，再到 Actions 里打开失败的那次 Publish，点 Re-run failed jobs。
  - 在本机发布。钥匙串里要有 token，没有就先 `cargo login --registry crates-io`：

    ```sh
    git switch --detach vX.Y.Z
    cargo publish --locked --registry crates-io   # 本机 cargo 配了 ustc 镜像，所以要指定 crates-io
    git switch main
    ```

  crates.io 上的版本一旦发出就不能覆盖。有严重问题只能 `cargo yank --version X.Y.Z --registry crates-io`，然后发一个新版本。
- **tap 没更新**：先看 tap 的 Actions 里 Update cck 的日志，修好后点 Run workflow。还不行就手动更新：在 tap 的 checkout 里运行本仓库的 `scripts/brew-formula.sh X.Y.Z > Formula/cck.rb`，提交 `cck X.Y.Z` 并推送。

## 安全说明

- **`CARGO_REGISTRY_TOKEN` 是长期凭据**，只存在 `release` 环境里：
  - 只有 `v*` tag 触发的 job 能读到它。
  - 编译校验（会运行依赖的 build script 和 proc macro）放在另一个 job 里，那个 job 拿不到 token。
  - 读 token 的 job 只做上传（`cargo publish --no-verify`），不编译。

  这两件事必须分在两个 job 里：同一个 job 的各个步骤跑在同一台机器上，前面步骤启动的进程能读到后面步骤的环境变量。
- **token 被盗的后果**：攻击者能发布恶意的 cck 版本，发出去的版本只能 yank、删不掉。一旦发现：
  - 立刻到 <https://crates.io/settings/tokens> 吊销；
  - 核对 <https://crates.io/crates/cck/versions> 上有没有不是你发的版本。
- **发布需要两个人工动作**：推 tag 和点 Publish。tag 规则集挡住其他人推 `v*` tag，但挡不住你自己的账号被盗。
- **action 都固定到了 commit SHA**：
  - Dependabot 每周把升级合成一个 PR，只提已经发布满 7 天的版本。
  - 合并前，在 PR 里点开 action 的 compare 链接，看一眼两个 commit 之间改了什么。
  - homebrew-tap 也是同样的配置。
- **两个生成脚本要同步改**：tap 用的 `scripts/cck-formula.sh` 是本仓库 `scripts/brew-formula.sh` 的副本。
