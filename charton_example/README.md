# Charton 数据图表实验室

参考本机 `/Users/gerald/test/rust/charton` 的源码和 examples，实现 **60 个可直接运行的图表示例**。依赖使用 crates.io 的 Charton `0.10.1`，保持与参考项目版本一致，不要求运行时访问该本机路径。

默认生成 SVG、PNG、PDF 和中文说明的本地图集。浏览器页面支持分类、搜索、SVG / PNG 切换、点击放大、键盘左右切图、格式下载、Rust 源码查看，以及五份共享数据表的预览和 CSV 下载。全部资源保存在本地，直接打开 HTML 即可，无需启动 Web 服务。

## 运行

```sh
cargo run
open gallery/index.html
```

首次编译需要联网下载 Cargo 依赖，后续运行和浏览均不需要网络。CPU 后端无需 GPU；默认输出 960 × 600 像素 PNG。

```sh
cargo run -- --help
cargo run -- --list
cargo run -- --only candlestick,raincloud,waterfall --format svg
cargo run -- --category 统计分布 --scale 2
cargo run -- --format png --output gallery/cpu
```

`--only` 使用下表中的 ID，多个 ID 用逗号分隔，也可重复传入。`--category` 接受分类中文名称。`--format` 接受 `svg`、`png`、`pdf`、`all`，默认为 `all`；为保证图集始终可浏览，每种模式都会保留 SVG 预览。

`--scale` 仅调整 PNG 像素密度，范围为 `0.25..=4`。例如 `--scale 2` 输出 1920 × 1200 PNG，SVG / PDF 仍然保持矢量画布尺寸。多次运行同一个目录会更新相应文件和图集清单，先前生成但本次未选中的图像不会被删除。

## wgpu 渲染

```sh
cargo run --features wgpu -- --backend wgpu --format png --output gallery/gpu
open gallery/gpu/index.html
```

可以先渲染少量示例：

```sh
cargo run --features wgpu -- --backend wgpu --format png \
  --only scatter,candlestick,violin_box,contour --output gallery/gpu-preview
```

使用 Charton 的 `WgpuRenderer` 离屏绘制 PNG，重复利用 GPU 设备和渲染器。无需窗口或事件循环。在 macOS 上使用 wgpu 支持的 Metal 图形接口；其他系统需要可用的受支持图形设备。

Charton 的 GPU 渲染器输出**预乘 alpha 的 RGBA**，本例用相同像素语义的 tiny-skia Pixmap 编码 PNG，避免透明边缘变暗。文字由 Charton 在 CPU 上合成。

`dashboard`、`marginal`、`linked_panels` 使用 `Composition`，其 PNG 通过 Charton 的 CPU 接口渲染；其余 57 个示例在选择 wgpu 时使用 GPU。控制台、页面卡片及 `manifest.json` 均记录实际 PNG 后端。SVG / PDF 始终使用各自的矢量后端，不随 `--backend` 改变。未编译 wgpu feature、未选择 PNG 或 GPU 初始化失败时会报告错误。

这是一套离屏渲染和导出示例；交互由生成的 HTML 图集提供。

## 示例索引

| 分类 | 数量 | ID |
| --- | ---: | --- |
| 基础图表 | 18 | `bar`, `horizontal_bar`, `grouped_bar`, `stacked_bar`, `normalized_bar`, `diverging_bar`, `lollipop`, `line`, `multi_line`, `step_line`, `smooth_line`, `scatter`, `bubble`, `shape_scatter`, `area`, `stacked_area`, `normalized_area`, `streamgraph` |
| 统计分布 | 16 | `histogram`, `grouped_histogram`, `normalized_histogram`, `density`, `cumulative_density`, `ecdf`, `boxplot`, `grouped_boxplot`, `violin`, `grouped_violin`, `violin_box`, `raincloud`, `jitter`, `beeswarm`, `quasirandom`, `rug` |
| 科学与坐标 | 13 | `pie`, `donut`, `rose`, `wind_rose`, `heatmap`, `annotated_heatmap`, `density_2d`, `contour`, `density_contour`, `facet_wrap`, `facet_grid`, `log_scatter`, `spiral` |
| 图层与变换 | 10 | `errorbar`, `bar_errorbar`, `waterfall`, `candlestick`, `dumbbell`, `slope`, `bump`, `ribbon`, `rolling_mean`, `regression` |
| 组合布局 | 3 | `dashboard`, `marginal`, `linked_panels` |

## 代码组织

| 文件 | 内容 |
| --- | --- |
| `src/charts/basic.rs` | 柱、线、点、面积及堆叠方式 |
| `src/charts/statistical.rs` | 分箱、核密度、分位数、点排列 |
| `src/charts/scientific.rs` | 极坐标、热力、等高线、分面、对数和参数路径 |
| `src/charts/recipes.rs` | 误差棒、瀑布、OHLC、排名、回归、移动平均 |
| `src/charts/layouts.rs` | 网格、边际分布和共享横轴布局 |
| `src/charts/mod.rs` | 示例注册、画布尺寸和通用样式 |
| `src/data.rs` | 固定种子合成数据和确定性网格 |
| `src/export.rs` | 各格式导出、CPU / GPU 分派、CSV 和源码快照 |
| `src/cli.rs` | 命令行参数与输入校验 |
| `src/gallery.*` | 图集 HTML、样式、交互和清单生成 |

每个绘图函数可以单独阅读和复用。例如分组柱状图的核心代码：

```rust
chart!(data::sales()?)?
    .mark_bar()?
    .encode((
        alt::x("product"),
        alt::y("revenue"),
        alt::color("region"),
    ))?
    .with_title("Revenue by product and region")
```

修改某个示例后，可通过 `cargo run -- --only 示例ID` 只重新生成该图。

## 数据与输出

共享数据表包括：产品与区域销售额（15 行）、三条业务时间序列（108 行）、三类观测与两个队列（300 行）、一周活动网格（42 行）、规则标量场（1681 行）。CSV 保留完整数据，页面预览前 12 行。瀑布、蜡烛、哑铃等配方的专用小数据表在对应函数内直接定义。

所有数据均为演示用合成数据。固定种子使数据值可复现；字体和图形驱动差异可能导致不同机器的图像字节不同。图表内使用英文标题以减少跨平台字体依赖，图集说明使用中文。`ribbon` 的带宽为示意数值，`errorbar` 使用样本标准差，`regression` 使用合成样本计算普通最小二乘直线。

默认目录结构：

```text
gallery/
  index.html             中文交互图集
  gallery.css / .js       本地样式与脚本
  manifest.json          示例信息、格式路径、尺寸、密度和 PNG 实际后端
  bar.svg / .png / .pdf   各图表导出文件
  ...
  data/*.csv             五份共享数据表
  src/charts/*.rs         构建本次图集时的绘图源码快照
  src/data.rs             数据生成源码快照
```

## 检查

```sh
cargo fmt -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo run -- --format all
cargo run --features wgpu -- --backend wgpu --format png --output gallery/gpu
```

最后两条会实际构建并导出所有示例，因此也会检查数据变换、图层组合和渲染路径是否正常。
