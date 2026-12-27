# 从这个示例理解 NSH

这里的 NSH 是用户界面运行时。GPUI Kit 提供宿主桌面窗口和控件；NSH 运行嵌入的应用，管理响应式状态及布局，并通过 GPUI 后端绘制内容。TSX 描述的 `View`、`Text`、`Scroll`、`Input` 不需要一个浏览器页面。

本项目采用两条入口：默认使用 `App::Js(bundle)`，把构建好的 TSX 应用加载进宿主；`--rust` 使用 `App::Rust(Root::of::<Counter>())`，直接运行 Rust 组件。

## 1. 一个宿主窗口，多个 NSH 引擎

阅读 `src/main.rs` 的 `Shell::new` 和 `open_app`。

```text
GPUI Kit window
├── GPUI Kit sidebar / input / toolbar
├── AppView: Ticket A → NSH engine A → App.tsx
├── AppView: Ticket B → NSH engine B → App.tsx
└── GPUI Kit popovers / dialogs / notifications
```

`AppView::new` 创建一个嵌入视图，`view.load(NshApp::Js(bundle))` 启动内容；把 `Entity<AppView>` 作为 GPUI element 的 child 放进布局即可。`inline_root: true` 让 TSX 的根组件直接挂在这个面板内，而不是由默认桌面根处理方式另开窗口。

两个视图分别加载同一个 bundle，但运行实例不同。Quantity、Extended hours、错误文本和“哪些订单由自己提交”的 ID 列表都是各自的 signal，互不覆盖。两张票据共享的数据由宿主主动提供。

`Layout::Single` 只改变宿主渲染的布局，`Pane.view` 仍持有原来的 entity，所以切回双面板后局部状态仍在。`toggle_pane` 则移除该 entity，释放视图并停止其引擎；重新打开会创建新的视图。宿主仍在，因此它持有的订单不会随某张票据关闭而消失。

## 2. TSX 不是浏览器构建流程

阅读 `build.rs` 和 `app/nsh.json`。

`build.rs` 调用 crates.io 的 `nsh-bundler`，从 `app/App.tsx` 开始处理导入、TSX 和样式，输出 JavaScript、source map、应用标识、能力声明以及导入的资源。`cargo:rerun-if-changed` 让 Cargo 跟踪整个 `app/` 目录。

构建时提供 `nsh-base::registry()` 的 `SetDescription`，让打包器了解内置 UI 集合；宿主提供的 `host/trading`、`host.switch` 和 `host.watchlist` 按名称在运行时连接，所以不需要把宿主实现编译成 JavaScript。

本示例选择源码 bundle：`Bundle::read` 读取 `bundle.js`，交给运行时编译执行。`bundle.js.map` 用于关联错误位置。发布构建启用 minify；它仍是源码 bundle，不能将其等同于签名包或预编译字节码。

## 3. signal、computed、linkedSignal 和组件清理

阅读 `app/App.tsx` 的 `App`。

- `signal` 保存当前值，例如数量 `quantity` 和扩展时段开关 `extended`。
- JSX 中读取 signal，建立界面与数据的依赖关系。
- `computed(() => quantity() * desk().price)` 派生订单金额，在确认操作中读取。
- `linkedSignal(() => desk().symbol)` 让文本框跟随宿主选择，又允许用户编辑草稿。
- `cleanup(Trading.on(...))` 保存订阅返回的停止函数，组件销毁时调用它。

因此，选择股票和修改数量有不同的传播范围。`Trading.select` 修改共享 desk，所有订阅方收到更新；`quantity.set` 只修改当前引擎里的 signal。

派生值使用 `computed`；既需要派生又需要手动编辑的值使用 `linkedSignal`。`effect` 更适合日志等外部副作用，这里不使用 effect 再写入另一个 signal，避免产生额外的响应式写入轮次。

`app/ui.tsx` 把常用布局封装成 Button、Card、TextField 和 Stepper。这些是应用自己的界面组件；它们通过 NSH primitive、`nsh/base` 的 Input 和 Tailwind token 类组合起来。

## 4. nativeModule：JavaScript 调用 Rust

阅读 `src/trading.rs` 的 `Trading`、`registry`，以及 `app/App.tsx` 的 `TradingApi`。

Rust 侧用 `#[module]` 声明 `Trading` 的方法，再通过 `Registry::ui_set("host/trading")` 注册这个模块。宿主启动时调用：

```rust
nsh::set_ui_sets(vec![nsh_base::registry(), trading::registry()]);
```

TSX 使用相同名称获取接口：

```ts
const { Trading } = nativeModule<{ Trading: TradingApi }>("host/trading");
```

此后 `Trading.quote`、`Trading.select` 和 `Trading.placeOrder` 调用对应 Rust 方法。Rust 的 snake_case `place_order` 对应 JS 的 `placeOrder`。TS 中的接口描述调用约定，实际实现仍由 Rust 注册表提供。

`#[derive(JsObject)]` 的 `Desk`、`Order` 和 `Position` 描述结构化返回值；`#[derive(PropEnum)]` 的 `Side` 对应 JS 的 `"buy" | "sell"`。`Result<_, String>` 的错误在 JS 调用处变成异常，`place` 的 `try/catch` 将消息写入 signal，显示在票据中。

股票代码、数量边界和持仓更新都由 Rust 校验及处理。Stepper 的范围限制只是界面交互的一部分；Rust 侧仍检查 `1..=1000`。

## 5. watch：多个引擎共享同一份宿主状态

阅读 `src/trading.rs` 的 `DESK`、`select`、`place`、`Trading::on`，以及宿主的 `_desk` 任务。

`tokio::sync::watch` 保存最新的 `Desk` 快照。宿主和每个票据各自订阅，不需要在 GPUI 主线程与 NSH 引擎之间直接共享 UI 对象。

```mermaid
flowchart LR
    Host[GPUI Kit 宿主] -->|select| Desk[宿主 Desk / watch]
    A[NSH Ticket A] -->|Trading.select / placeOrder| Desk
    B[NSH Ticket B] -->|Trading.select / placeOrder| Desk
    Desk -->|watch.changed| Host
    Desk -->|Callback.post| A
    Desk -->|Callback.post| B
```

`Trading::on` 先推送当前快照，再等待变化，并通过 `Callback<Desk>::post` 把值送回调用方；`CallCx::start` 启动属于调用方的异步工作。返回的 `Stop` 用于停止回调。

宿主用 GPUI 的 `cx.spawn` 等待同一个 watch channel，在 entity 更新中替换 `self.desk` 并调用 `cx.notify()`。这里使用 Tokio 的同步通道，不需要给 GPUI 的 main 加一个 `#[tokio::main]`。

watch 是“最新状态”通道，慢订阅者可以跳过中间快照，适合当前展示的选股、订单和持仓汇总。它不是保证每个事件都被逐条处理的持久化日志。

这个演示把 desk 放在进程级 `LazyLock` 中，以便单窗口共享。多窗口、多账户或多租户应用应按业务实例管理状态，通过各视图的上下文提供自己的服务。

## 6. nativeComponent：NSH 布局中嵌入 GPUI Kit 控件

阅读 `src/switch.rs`、`src/watchlist.rs` 及 `open_app` 中的 `register_component`。

这是从 NSH 到宿主控件的桥接。宿主注册 `host.switch`、`host.watchlist` 的 factory；每次 NSH 挂载一个同名节点时，factory 创建其 Rust `NativeComponent` 实例。TSX 使用 `nativeComponent` 声明属性和事件，再像普通组件一样使用它。

桥接过程包含四部分：

| 方法 / API | 责任 |
| --- | --- |
| `render` | 返回 GPUI element，在 NSH 分配的位置绘制控件 |
| `set_prop` | 接收 TSX 传来的 `label`、`checked` 或 `symbol` |
| `ComponentContext::set_size` | 将控件测量结果提供给 NSH 布局 |
| `ComponentContext::emit` | 把点击和键盘操作转换为 TSX 监听的事件 |

例如 `HostSwitch` 的数据流是 `extended()` → `checked` → Rust GPUI Kit Switch；用户点击后，Rust 发出 `change` 事件，TSX 的 `onChange` 更新 `extended`。这里传递的是属性和事件，不是把 NSH signal 直接交给 GPUI。

Watchlist 的 `symbol` 由共享 desk 驱动；按钮触发 `select` 事件后，TSX 再调用 `Trading.select`。这解释了为何票据里的原生按钮能让整个工作台更新。

## 7. 原生控件的键盘焦点和尺寸

阅读两个原生组件的 `focus_handle` 和 `render`。

原生组件提供 FocusHandle，让 NSH 与 GPUI 协调 Tab 顺序。开关处理 Space / Enter；Watchlist 处理 Left / Right / Home / End，并显示焦点环。

宿主组件本身、NSH 输入框和嵌入 NSH 的 GPUI 组件分别管理自己的输入，但都处在同一个窗口中。不要额外再让子控件和外层控件各自成为重复的 Tab stop。

组件的尺寸需要明确回报，不能只在 GPUI 内部设置宽高。Show layers 打开时，组件还给标签预留空间；关闭时去掉这部分宽度，并再次通知 NSH 测量结果。

## 8. 异步模块方法与宿主确认对话框

阅读 `Trading::confirm` 和 `src/main.rs` 的 `confirm`。

票据内的异步 `place` 先 `await Trading.confirm(...)`。Rust 方法把 `Confirm` 请求送入 mpsc channel，并等待对应的 oneshot 回复。GPUI 宿主接收请求，打开自己的 AlertDialog，然后将确认或取消结果写回 oneshot。

```text
TSX await confirm
  → Rust async module method
  → mpsc Confirm request
  → GPUI Kit AlertDialog
  → oneshot<bool>
  → JS Promise resolved
  → confirmed: Trading.placeOrder
```

对话框可能因 OK、Cancel、Esc 或关闭而结束。宿主把 Sender 放在 `Option` 中，第一次回复后取走它，避免多个关闭路径重复回复。

引擎等待自己的异步结果，GPUI 主线程继续处理窗口事件。取消不产生订单。在没有确认接收方的 `--alone` 演示模式，方法直接同意；真实业务应明确设计这类缺少宿主交互能力时的策略。

## 9. Popover / Dialog 可以覆盖 NSH 内容

宿主 Positions Popover 由 GPUI Kit 创建，股票列表里的信息按钮也创建 GPUI Kit Popover。它们在同一个窗口的宿主覆盖层上显示，可以盖过 NSH 票据，而不是被限制在某张票据的矩形内。

这适用于现有应用保留全局菜单、提示、确认窗口等交互，同时将一部分内容交给 NSH。示例中的弹层也可以用点击外部或 Esc 关闭。

## 10. 同一个主题，三类界面

阅读 `src/theme.rs`、`themes/violet.json`、`app/ui.tsx`。

GPUI Kit 的 `Theme` 是宿主主题来源。`nsh_theme` 把当前颜色映射到 NSH 的 background、foreground、card、primary、muted、border、input、ring 等 token，同时转换圆角和字体；`set_appearance` 传递明暗模式。

宿主通过 `observe_global::<Theme>` 监听变化，并更新所有仍打开的 AppView。GPUI Kit 原生组件直接读取宿主 Theme；NSH 组件通过 token 类使用转换后的主题，所以它们也跟随 Violet theme。

仅设置 appearance 只能表达明暗模式，不能携带自定义品牌色。完整同步需要颜色 token 和 appearance 两部分。票据中的卡片和输入框使用 `bg-card`、`border-border`、`text-foreground` 等语义类，避免硬编码一套与宿主无关的灰色。

## 11. Show layers 用于理解嵌入边界

阅读 `src/layers.rs`。

这是本应用提供的演示工具：一个 GPUI Global 控制 NSH 外框、原生组件外框和说明标签。它不是 NSH 自动生成的调试面板。

打开后，可以看到 NSH surface 与里面的 GPUI 控件；关闭后则呈现整体界面。组件既要绘制边框，也要调整自己的尺寸，防止标签压住内容。

## 12. 纯 Rust 组件入口

运行 `cargo run --locked -- --rust`，阅读 `src/counter.rs` 和 `src/rust_demo.rs`。

`#[component]` 声明 Rust NSH 组件，`signal` 保存状态，`view`、`text` 和 `nsh_base::button` 描述界面。宿主通过 `Root::of::<Counter>()` 和 `App::Rust` 加载它，与 JS 路径使用同一种 AppView。

这条入口展示 NSH 不要求应用界面必须由 TSX 编写。不过本项目同时包含默认的 TSX 示例，因此即使选择 `--rust`，Cargo 仍会执行打包 build script 并构建整个二进制依赖。它是运行入口选择，不是精简编译特性。

## 可以从哪里继续扩展

- 增加一个 Rust 服务：在 `Trading` 添加模块方法和数据结构，再更新 TSX 接口与调用。
- 嵌入新的 GPUI 控件：实现 `NativeComponent`，注册唯一名称，并明确属性、事件、尺寸和焦点契约。
- 加第三个独立应用：创建新的 AppView，让它订阅共享服务，或提供独立业务上下文。
- 分离共享状态和本地草稿：把需要跨面板同步的数据留在宿主，把临时输入留在各引擎 signal。
- 发行应用：把 bundle 和资源随安装包部署，并传入稳定资源路径；当前构建输出路径用于开发运行。

网络、持久化、签名分发和热更新不在当前示例范围内。这里能直接运行并观察的是嵌入、响应式 UI、模块互操作、原生组件、主题和生命周期。
