# VK / SPECTRA

一个真正使用 **vk-graph** 构建的 Vulkan 图形实验室：8 个动态场景、8 个独立示例入口、可调 HDR 后处理、渲染资源预览，以及无需窗口的 PNG 导出。

![八个场景的真实 GPU 渲染](docs/scenes.jpg)

![交互式展厅与资源检查器](docs/gallery.jpg)

依赖直接指向你指定的参考源码 `../../../test/rust/vk-graph`，便于对照接口和继续修改库。这里没有复制参考仓库的示例资产；所有场景由本项目的 GLSL 程序生成。

## 启动

需要 Rust **1.95 或更新版本**、`glslc`，以及支持 Vulkan 的设备。macOS 使用系统 Vulkan loader 和 MoltenVK，通过 Metal 绘制，不要求硬件光追，也不在构建时重新编译 MoltenVK。

```sh
# macOS 安装着色器编译工具；已经安装时无需重复执行
brew install shaderc vulkan-loader molten-vk

# 交互式展厅，推荐 release 运行
cargo run --release

# 自动轮播，每 12 秒切换场景
cargo run --release -- --tour

# 指定场景、窗口尺寸
cargo run --release -- --scene particles --width 1600 --height 1000

# 打开资源检查器，并保存包含 UI 的窗口截图
cargo run --release -- --inspect --screenshot captures/gallery.png --frames 30

# 查看全部命令和场景
cargo run -- --help
cargo run -- --list
```

Linux / Windows 需要系统 Vulkan 驱动和 Vulkan SDK 中的 `glslc`；不使用 MoltenVK。可以用 `GLSLC=/path/to/glslc` 指定编译器。移动本项目后，需要同步修改 `Cargo.toml` 中的三个本地依赖路径。

macOS 会自动发现 `/opt/homebrew` 或 `/usr/local` 下的 Vulkan loader，用子进程环境设置动态库路径和 MoltenVK ICD；已有的 `VK_DRIVER_FILES` / `VK_ICD_FILENAMES` 设置会保留。

## 八个示例

| 入口 | 画面 | vk-graph / Vulkan 功能 |
| --- | --- | --- |
| `01_materials` | 49 颗不同粗糙度、金属度的 PBR 球体，三盏运动彩灯和发光地台 | 顶点/索引缓冲、反射生成顶点布局、一次索引实例化绘制、深度附件、计算到图形的资源转换 |
| `02_nebula` | 蓝紫色程序化星云、尘埃、星点与辉光 | 计算管线、8×8 工作组、FBM 分层积分、RGBA16F storage image |
| `03_aurora` | 青绿和紫色的极光光幕、星空、远山 | 程序化计算图像、逐帧 uniform、GPU 图像采样 |
| `04_ocean` | 落日反射、起伏海面和蓝色生物荧光 | 高度场迭代求交、法线、Fresnel、HDR 高光 |
| `05_tunnel` | 沿纵深飞行的霓虹隧道 | 极坐标映射、时间动画、HDR 发光与后处理链 |
| `06_fractal` | 可旋转观察的八次 Mandelbulb 分形 | 距离估计、ray marching、表面法线、质量切换 |
| `07_particles` | 65,536 粒子组成的旋臂星系 | compute 写 SSBO → vertex 读 SSBO、六顶点实例化 billboard、加法混合、自动 barrier |
| `08_reaction` | 不断生长的彩色反应扩散纹理 | Gray–Scott、两张持久化 RG32F 图像、多次 ping-pong dispatch、push constants、跨帧资源状态 |

```sh
cargo run --release --example 01_materials
cargo run --release --example 02_nebula
cargo run --release --example 03_aurora
cargo run --release --example 04_ocean
cargo run --release --example 05_tunnel
cargo run --release --example 06_fractal
cargo run --release --example 07_particles
cargo run --release --example 08_reaction
```

每个入口都支持同样的参数、场景切换和控制面板。公共实现集中在 `src/renderer.rs`，入口只决定初始场景，避免八套重复的窗口和资源管理代码。

## 交互

| 操作 | 效果 |
| --- | --- |
| `1`–`8` / 左右方向键 | 切换场景 |
| `Space` | 暂停 / 继续；反应扩散也会暂停 |
| `H` | 隐藏 / 显示整个界面 |
| `G` | 打开 / 关闭渲染图检查器 |
| `R` | 重置时间并重新播种模拟 |
| 鼠标右键拖动 | 调整 PBR、粒子和分形场景的观察角度 |
| 滚轮 | 缩放上述场景 |
| `Esc` | 退出 |

左侧可调曝光、Bloom、色差、渲染比例、动画速度。粒子场景额外提供亮度；反应扩散可调 feed rate、每帧迭代次数，并重新播种。渲染比例只影响场景和后处理，UI 保持窗口原生分辨率。

检查器展示**代码声明的逻辑阶段**以及真正的 HDR / Bloom 中间纹理。这不是驱动实际提交顺序或 GPU 性能分析器：vk-graph 可以合并或重新安排命令。底栏 FPS 是应用帧率估计，不是 GPU 时间戳。

## 离屏渲染与截图

同一套渲染代码可以直接绘制到 Vulkan 图像，经 GPU → CPU 缓冲读取保存 PNG。不需要显示服务器，也不使用桌面截图。

```sh
# 一次导出八个场景
cargo run --release -- --capture-all --width 1440 --height 960

# 只导出指定场景，在确定的动画时刻渲染
cargo run --release -- --headless --scene ocean --time 12 --output captures/sunset

# 反应扩散需要迭代才能长出纹理
cargo run --release -- --headless --scene reaction --frames 120

# 快速检查全部管线
cargo run --release -- --capture-all --width 640 --height 400 --frames 2

# 打开验证层；需要系统安装 VK_LAYER_KHRONOS_validation
cargo run --release -- --debug
```

默认输出 `captures/<scene>.png`。离屏模式使用原始分辨率、固定时间步长；反应扩散默认计算 48 帧，其余场景默认 1 帧。`--frames N` 在交互模式表示自动运行 N 帧后退出。

`--screenshot <path>` 使用交换链图像读取，包含 UI，支持 RGBA8/BGRA8 表面；读取前等待 GPU 完成，保存一张之后继续运行。它会有一次等待开销。截图不依赖操作系统的录屏权限。

## 渲染图如何组织

```mermaid
flowchart TD
    U[Host-visible frame uniform] --> S[Compute scene → RGBA16F HDR]
    R0[Persistent chemical A] --> RD[Gray–Scott compute / ping-pong]
    R1[Persistent chemical B] --> RD
    RD --> S
    S --> M[Optional PBR indexed instances + depth]
    S --> P[Optional additive particle billboards]
    PC[Particle compute → SSBO] --> P
    M --> B[Half-resolution extract + Gaussian blur × 4]
    P --> B
    S --> B
    B --> C[Composite: ACES + lens fringe + vignette + dither]
    C --> E[egui → swapchain → present]
    C --> H[Offscreen image → readback buffer → fence → PNG]
```

主要对应关系：

- `Graph::bind_resource` 把 `Arc<Image>`、`Arc<Buffer>` 或池中的租借资源绑定为节点。
- `begin_cmd / bind_pipeline / shader_resource_access / record_cmd` 声明阶段、描述符及访问类型；同步、图像布局转换和描述符分配交给 vk-graph。
- `LazyPool` 管理每帧 uniform、HDR、深度和 Bloom 临时资源；跨帧化学场和粒子缓冲显式保留。
- `GraphicsPipeline` / `ComputePipeline` 使用 SPIR-V 反射建立着色器资源布局，不手写 Vulkan 描述符集。
- 反应扩散和 Bloom 使用 push constants 传递每次 dispatch 的小参数；`FrameUniform` 使用明确的 `std140` 对齐。
- 离屏读取先声明 `HostRead`，再 `finalize().queue_submit(...)`，等待 fence 后读取映射内存。

本项目重点演示常用的计算、光栅化、资源与后处理流程。没有声称覆盖硬件光追、mesh shader、bindless、显式多队列或 VR；这些功能可以继续参考原仓库的对应示例。

## 源码导航

```text
src/lib.rs          CLI、场景目录、窗口输入、离屏捕获
src/renderer.rs     管线、缓冲、图像池、资源访问和渲染图
src/ui.rs           展厅面板、参数控制、中间纹理检查器
shaders/common.glsl uniform、噪声、调色和相机工具
shaders/scene.comp  六类程序化场景、3D 背景与化学场着色
shaders/mesh.*      GGX PBR 球体实例化
shaders/particles.* GPU 粒子生成和 billboard 绘制
shaders/reaction.comp Gray–Scott 反馈模拟
shaders/bloom.comp  亮部提取、可分离 Gaussian 模糊
shaders/composite.frag 色调映射、色差、暗角、抖动
examples/           八个可单独运行的入口
build.rs            构建时 glslc → SPIR-V
```

`shaders/` 内容变动后 Cargo 会重新编译着色器；本项目不提供运行时热更新。若高分辨率星云或分形运行较慢，调低左侧 Resolution，或关闭分形的 Fine ray marching。

## 已知运行限制

在本机 Apple M4 Max + MoltenVK 1.4.2 上，窗口模式可运行并保存截图，但参考库的 present-wait 路径会返回超时，窗口辅助库随后记录 `surface lost; abandoning current frame` 并重建交换链。这可能影响连续动画的流畅性；本项目没有修改参考仓库。离屏渲染不使用交换链，八个场景均已实际导出验证。

依赖链中的 `block 0.1.6` 会触发 Rust 的 future-incompatibility 提示；当前编译可通过。这来自窗口依赖，不是本项目的 Clippy 警告。

已执行 `cargo check --all-targets`、`cargo clippy --all-targets -- -D warnings` 和 release 离屏渲染。`docs/scenes.jpg` 来自 1440×900 的八张实际输出，`docs/gallery.jpg` 来自交换链读取的真实窗口界面。
