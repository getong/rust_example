# 观数 · CPUI Chart Studio

使用 **CPUI 0.3.0** 构建的原生 Rust 数据可视化示例，参考 `/Users/gerald/test/rust/cpui` 的 Canvas、布局、主题与 Table 接口。保留 crates.io 依赖，运行时不依赖参考项目目录。

![观数数据图表示例](docs/preview.png)

```sh
cargo run -p cpui_chart
```

首次编译需要下载依赖。桌面窗口需要图形环境；中文显示使用系统字体回退。

## 图表与交互

| 图表 | 展示内容 | 模块 |
| --- | --- | --- |
| 折线面积图 | 本期 / 上期营收走势、渐变面积 | `charts/line.rs` |
| 分组柱状图 | 各采样区间的两期营收对比 | `charts/bar.rs` |
| 饼图 | 五类渠道的营收占比 | `charts/pie.rs` |
| 环形图 | 设备访问份额与总访问量 | `charts/pie.rs` |
| 比例图 | 各渠道实际营收 / 目标营收 | `charts/ratio.rs` |
| 雷达图 | 两期六维运营评分 | `charts/radar.rs` |
| 散点图 | 广告投入 / 回报，按投放类型着色 | `charts/scatter.rs` |
| 热力图 | 星期 × 2 小时时段的相对活跃度 | `charts/heatmap.rs` |

- 选择近 7 / 30 / 90 天，同步更新所有图表、指标与表格。
- 按趋势、占比、对比筛选图表，使用稳定的 `ui.key` 保留组件身份。
- 刷新生成下一组可复现的示例数据；切换周期后仍使用当前样本版本。
- 所有图表提供悬停提示；饼图、环形图、散点图还会突出当前数据。
- 支持浅色 / 深色主题、随窗口宽度调整的图表网格和纵向滚动。
- 明细表支持点击表头排序，营收、访问、订单与顶部指标保持一致。

## 模块结构

```text
src/
├── main.rs          # 程序入口、窗口选项
├── app.rs           # 页面布局、周期 / 分类 / 主题状态
├── data.rs          # 数据模型、可复现的模拟数据、指标计算
├── theme.rs         # 主题与共享图表色板
├── widgets.rs       # 指标卡、品牌、可排序明细表
├── preview.rs       # 无窗口离屏渲染，导出 PPM 图片
└── charts/
    ├── mod.rs       # 图表类型、分类、公共卡片与分发
    ├── common.rs    # 坐标映射、网格、图例、提示框等绘图工具
    ├── line.rs
    ├── bar.rs
    ├── pie.rs       # 饼图与环形图共用扇区几何
    ├── ratio.rs
    ├── radar.rs
    ├── scatter.rs
    └── heatmap.rs
```

绘图直接使用 `ui.canvas(...).paint(...)` 和 `Painter`，无需 WebView、GPU 或第三方图表库。画布尺寸来自布局结果，鼠标坐标从窗口坐标转换为画布坐标；首帧尺寸为零时跳过绘图，由 CPUI 在布局完成后重绘。

`Dataset::demo` 是模拟数据入口。实际接入数据时替换这里，并保持 `Dataset` 的渠道营收之和与趋势采样总额一致即可。趋势图的 `D` 表示所选周期内的相对天数，纵轴单位为千元；每个采样点表示对应区间的营收。雷达评分、广告计划及活跃度是独立的演示指标，不代表真实业务结果。比例图的条形最大显示 100%，超额完成的实际百分比与数值保留在标签和提示中。

## 离屏预览

无需打开窗口即可渲染整页，适合检查绘图和响应式布局：

```sh
cargo run -p cpui_chart -- --snapshot /tmp/cpui-chart.ppm
cargo run -p cpui_chart -- --snapshot /tmp/cpui-chart-dark.ppm --dark
cargo run -p cpui_chart -- --snapshot /tmp/cpui-chart-narrow.ppm --narrow
```

输出为不需要额外图片编码依赖的 PPM 格式。macOS 可用 `sips -s format png /tmp/cpui-chart.ppm --out /tmp/cpui-chart.png` 转为 PNG。

```sh
cargo fmt --check -p cpui_chart
cargo clippy -p cpui_chart --all-targets -- -D warnings
```
