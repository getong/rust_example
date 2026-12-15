# 同一个 Panel 中的 Tab 通讯与状态同步

## 结构

```text
App
├── AppSettings (Global)：step
├── AppServices (Global)：Entity<CounterState>（唯一模型）
└── 原生 Window / Root / TabbedPanel
    ├── TabBar：选择当前标签
    ├── Tab 1 / CounterTab：独立局部次数与子视图
    ├── Tab 2 / CounterTab：独立局部次数与子视图
    └── 后续新增标签……（全部持有同一模型句柄）
```

`TabbedPanel` 持有标签列表，并观察全局 `gpui_router::RouterState`。
每个标签保存稳定编号、路径、标题以及页面 Entity 的 `AnyView`。
路由渲染已经创建的 Entity，切换标签时保留页面的局部状态。

模型在 `main` 初始化时创建一次，保存在 `AppServices` 中。
标签构造函数接收共享模型句柄，各标签不重复创建计数模型。

## 状态更新链

1. 某个标签的按钮调用共享 `CounterState` 的业务方法。
2. 模型修改数据并调用 `cx.notify()`。
3. 各标签保存的 `observe` 订阅通知自己的视图刷新。
4. 当前页面重新渲染；隐藏页面在下次显示时读取模型的最新值。

步长通过 `update_global<AppSettings>` 更新，页面使用 `observe_global` 订阅。
局部按钮只更新对应标签的 `local_clicks`，不修改共享模型。

## 演示步骤

运行 `cargo run`，在不同标签之间切换并操作计数器：

| 操作 | 预期结果 |
| --- | --- |
| Tab 1 中 A +1，然后切换 Tab 2 | 两个标签读取相同的 A 和 Total |
| Tab 2 切换步长，再增加 B | 其他标签同步看到共享计数和步长 |
| Tab 1 点击 Only this tab，再切换标签 | 局部次数只属于 Tab 1 |
| 返回 Tab 1 | 局部次数保留，页面未被重建 |
| New tab | 新标签读取已有共享计数，局部次数从零开始 |
| Reset both counters | 共享计数归零，各标签局部次数保留 |
| 关闭所有标签后再创建标签 | 新标签仍能读取保留的共享模型 |

## 生命周期

每个标签保存自己的 Subscription。关闭标签移除对应路由和 Entity，
GPUI 随后释放视图及其订阅。切换标签不会释放页面。
面板和 AppServices 持有模型，因此关闭所有标签后共享计数仍然保留。
应用退出后内存状态消失，本例不做计数持久化。

Tab directory 展示当前面板的标签，通过面板通知更新目录条目。
目录按稳定路径导航，并且只弱引用面板，避免持有已经关闭的页面。
