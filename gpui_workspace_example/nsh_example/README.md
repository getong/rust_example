# GPUI + GPUI Kit + NSH 功能示例

参考 `nsh/examples/embed-gpui`，在 GPUI Kit 桌面窗口里嵌入两个 NSH 应用。默认运行带有共享状态、Rust 模块、原生组件、弹窗和主题联动的模拟交易工作台；也保留最初的纯 Rust 计数器。

所有依赖均来自 crates.io，没有 `path`、`git` 或 `[patch]` 依赖。价格是固定的演示数据，买卖仅修改进程内存，不会连接券商或提交真实订单。

## 运行

在本目录执行：

```sh
cargo run --locked
```

macOS 需要 Rust 和 Xcode Command Line Tools。GPUI Fast 已启用运行时 Metal shader 编译。Linux / Windows 需要对应的 GPUI Fast 系统构建环境。首次构建包含 NSH 的 Rust 打包器及 JavaScript 引擎，耗时和依赖数量会多于单独的计数器。

其他运行方式：

```sh
cargo run --locked -- --rust
cargo run --locked -- --alone
cargo run --locked -- /path/to/bundle.js
cargo run --locked -- --alone /path/to/bundle-directory
```

`--rust` 打开纯 Rust 双计数器；`--alone` 仅打开一张 TSX 票据；路径参数可以是 JavaScript 源码 bundle 或包含 `bundle.js` 的目录。自己的 bundle 仍需符合本宿主注册的模块和组件接口。

`build.rs` 自动将 `app/App.tsx` 和依赖打包成 `OUT_DIR/app/bundle.js`，修改 `app/` 后再次运行 Cargo 即会重新打包。此过程由 Rust 实现，不需要 Node.js、npm 或单独安装 NSH CLI。运行时使用 `Bundle::read` 读取源码，再交给 NSH 的 JavaScript 引擎；本示例没有加载原始 QuickJS 字节码。

## 建议按这个顺序体验

1. 点击宿主左侧的 AAPL、MSFT、NVDA，观察两张票据同时更新；在工具栏输入代码并按 Enter，也会更新同一份状态。
2. 在 Ticket A 内点击股票按钮。它们实际是嵌在 NSH 布局内的 GPUI Kit 按钮。宿主和 Ticket B 也会跟随变化。
3. 在一张票据内调整 Quantity，另一张不会改变：数量、Extended hours 和错误提示属于各票据自己的状态。
4. 点击 Buy 或 Sell，在 GPUI Kit 确认对话框中确认。左右票据和宿主订单列表一起更新；票据区分 `this ticket` 和 `another ticket`。
5. 再次下单并取消，确认订单没有增加。输入不支持的股票代码后尝试提交，观察 Rust 校验错误如何显示在 NSH 界面。
6. 打开工具栏 Positions，查看盖在 NSH 面板上方的持仓弹层。票据内股票按钮旁的信息按钮也会打开 GPUI Kit Popover。
7. 切换明暗模式和 Violet theme，观察宿主、NSH 卡片、输入框、按钮及嵌入的原生控件一起变化。
8. 切换 Show layers：显示时，边框和标签区分宿主、NSH 应用、嵌入 NSH 的 GPUI 控件；关闭后查看整体效果。
9. 拖动分隔线，切换 Both tickets / Ticket A / Ticket B，再关闭并重新打开票据。隐藏保留引擎；关闭后，新票据的数量恢复默认值，但宿主持有的订单仍存在。
10. 使用 Tab 在宿主输入框、NSH 输入框和嵌入的原生控件间移动。股票控件支持方向键、Home / End，开关支持 Space / Enter。

`--alone` 模式没有宿主确认窗口，因此示例的 `Trading.confirm` 会直接返回同意，仅用于进程内模拟操作。

## 本项目演示的 NSH 能力

| 能力 | 对应代码 | 可以观察到的行为 |
| --- | --- | --- |
| 在已有 GPUI 应用中嵌入 NSH | `src/main.rs` 的 `open_app` | 一个窗口里运行两个 `AppView` |
| 每个 surface 独立运行 | `Shell::new`、`toggle_pane` | 两张票据的局部状态独立，关闭后释放引擎 |
| TSX / JavaScript 驱动界面 | `app/App.tsx`、`build.rs` | Rust 构建流程自动打包 TSX |
| 响应式 signal / computed / linkedSignal / cleanup | `app/App.tsx` 的 `App` | 派生金额、可编辑的联动输入及订阅清理 |
| 从 JavaScript 调用 Rust | `src/trading.rs` 的 `Trading` | `nativeModule` 调用报价、选股、下单函数 |
| Rust 返回结构化数据和错误 | `Desk`、`Order`、`Position` | Rust 对象进入 JS；错误进入票据提示 |
| Rust 向多个应用推送状态 | `watch`、`Trading::on` | 任意位置选股或下单，所有订阅方收到更新 |
| 异步 Rust / JS 调用 | `Trading::confirm`、宿主 `confirm` | JS 等待 Rust 异步函数和宿主确认结果 |
| 在 NSH 中使用 GPUI Kit 组件 | `src/watchlist.rs`、`src/switch.rs` | GPUI Kit 控件参与 NSH 布局和输入 |
| 原生组件双向属性 / 事件 | `set_prop`、`ComponentContext::emit` | TSX 更新 checked，Rust 控件回传 change |
| 自动尺寸及键盘焦点 | 原生组件的 `render`、`focus_handle` | 布局调整、焦点环和跨层 Tab 导航 |
| 宿主主题同步 | `src/theme.rs`、`themes/violet.json` | 颜色 token、字体、圆角和 appearance 同步 |
| 原生弹窗覆盖嵌入内容 | `positions_popover`、`confirm` | GPUI Kit Popover / Dialog 显示在 NSH 上方 |
| 纯 Rust NSH 组件 | `src/counter.rs`、`src/rust_demo.rs` | 不使用 TSX 的 `App::Rust` 挂载方式 |

逐项解释、调用链和扩展方法见 [docs/NSH_FEATURES.md](docs/NSH_FEATURES.md)。

## 代码结构

```text
src/
  main.rs         GPUI Kit 宿主、布局、搜索、订阅、弹窗、引擎管理
  trading.rs      Rust 原生模块、模拟订单、共享状态、异步确认通道
  watchlist.rs    嵌入 NSH 的 GPUI Kit 股票列表和信息弹层
  switch.rs       嵌入 NSH 的 GPUI Kit 开关
  layers.rs       显示各界面层的边框和标签
  theme.rs        GPUI Kit → NSH 主题转换
  rust_demo.rs    纯 Rust 示例的宿主
  counter.rs      纯 Rust NSH 响应式计数器
app/
  App.tsx         NSH 票据、局部状态和宿主模块调用
  ui.tsx          基于 NSH primitive / Input 的界面组件
  nsh.json        应用标识和元数据
themes/
  violet.json     GPUI Kit 的紫色明暗主题
build.rs          使用 nsh-bundler 自动打包 TSX 与资源
docs/
  NSH_FEATURES.md 功能解释、数据流及扩展说明
```

## 依赖和构建边界

| 依赖名 | crates.io 包 | 版本 / 用途 |
| --- | --- | --- |
| `gpui` | `gpui-fast` | `0.1.24`，GPUI 核心类型和事件 |
| `gpui-kit` | `gpui-kit` | `1.1.0`，启用 `gpui-fast`、组件和默认资源 |
| `nsh` | `nsh-platform-gpui` | `0.11.1`，嵌入后端，开启 JS |
| `nsh-core` | `nsh-core` | `0.11.1`，Rust 组件和模块声明 |
| `nsh-base` | `nsh-base` | `0.11.1`，基础组件、注册表和主题 |
| 构建依赖 | `nsh-bundler` | `0.11.1`，Rust 实现的 TSX 编译与打包 |
| `tokio` | `tokio` | `sync` 通道，跨引擎共享状态及确认消息 |

crates.io 上的 `nsh 0.4.2` 是另一个同名 shell 项目，因此这里用 `package = "nsh-platform-gpui"` 将 UI 后端重命名为 `nsh`。GPUI Kit 和 NSH 使用同一份 GPUI Fast，避免不同 GPUI 实现的类型冲突。

项目有独立 Cargo workspace，父目录已将其从 `members` 移到 `exclude`。发行应用时，需要一起部署生成的 bundle 和资源，并根据安装位置传入 bundle 路径；开发时的 `OUT_DIR` 绝对路径不是可分发资源目录。

这个例子集中于桌面嵌入、响应式 UI 和宿主互操作，没有演示网络请求、数据库、持久化、签名更新、移动端或浏览器部署。进程退出后模拟订单会丢失；`Trading` 的进程级共享状态也只用于这个单窗口示例。

## 验证

```sh
cargo fmt --check
cargo check --locked
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo tree --locked -i gpui-fast
```

测试覆盖主题转换、订单校验和持仓更新；界面联动、原生控件焦点和弹层可按前面的操作顺序检查。
