# 观数 · Rune Data Studio

用本地 `/Users/gerald/test/rust/rune` 构建的原生 Rust 数据表例子，参考 `cpui_workspace_example/cpui_chart` 的观数品牌、蓝紫色调、指标卡和渠道明细布局。页面以 Rune 的元素树和 `rune-kit::Table` 实现，无需 WebView。

```sh
cargo run
```

依赖通过 `Cargo.toml` 的绝对路径引用本地 Rune 源码；移动到其他机器时需要修改这两个路径。首次构建需要 Rust 2024 工具链以及依赖缓存或网络访问。macOS 使用 Metal 渲染。

- 60 个可复现的模拟渠道项目，提供近 7 / 30 / 90 天切换和样本刷新。
- 按渠道、投放状态、项目名称、编号、负责人组合筛选；搜索框支持清空，重置恢复全部项目。
- 营收、访问量、订单、整体转化率及底部合计均来自当前筛选结果。营收以整数分保存，转化率按总订单 / 总访问量计算。
- 点击表头排序，拖动表头边缘调整列宽，双击边缘复原；表格使用虚拟行和固定表头，支持横向与纵向滚动。
- 点击选择行，⌘ / Ctrl + 点击多选，Shift 连选，表格获得焦点后用方向键导航、⌘ / Ctrl + A 全选；底部显示选中营收。排序保留选择，改变筛选或刷新清空选择。
- 浅色 / 深色主题、舒适 / 紧凑行高、目标进度条、状态标签以及无结果空态。

指标卡右上角的小柱形是装饰图形，不表示真实时间序列。待优化、已暂停项目保留统计周期内的历史访问和成交。

Rune 自带离屏截图，可直接导出预览：

```sh
cargo run -- --snap docs/preview.png --size 1280x900 --scale 1
cargo run -- --snap /tmp/rune-table-dark.png --scene dark --size 1280x900 --scale 1
cargo run -- --snap /tmp/rune-table-filtered.png --scene filtered
cargo run -- --snap /tmp/rune-table-empty.png --scene empty
cargo run -- --snap /tmp/rune-table-narrow.png --size 900x760 --scale 1
cargo run -- --script scripts/demo.json --at 2 --snap /tmp/rune-table-demo.png
```

`scripts/demo.json` 演示组合筛选、切换周期、切换主题、调整行高以及刷新数据。

![浅色预览](docs/preview.png)

![深色预览](docs/preview-dark.png)

模块：`app.rs` 管理页面和交互状态，`data.rs` 生成模拟数据并计算指标，`theme.rs` 定义主题，`widgets.rs` 构建指标卡和数据表。
