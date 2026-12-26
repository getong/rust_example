# wide SIMD 与 GPU compute 对照

`wide` 在 **CPU** 上使用 SIMD 指令，不能把 Rust 运算直接搬到 GPU。
这个例子用同一个一维弹簧粒子模拟，分别演示标量 Rust、`wide::f32x8` 和可选的 `wgpu` compute shader。
每个粒子独立更新位置和速度，适合比较数据并行计算方式。

## 运行

```sh
cargo run --release
cargo run --release -- 1000003 512
cargo run --release --features gpu -- 1000003 512
```

两个参数分别是粒子数和每个粒子的模拟步数，必须为正整数。
默认 262147 个粒子、256 步；刻意使用非 8 的倍数，演示 SIMD 尾部处理。
GPU feature 才会编译 `wgpu`、`pollster` 和直接使用的 `bytemuck` 依赖，需要可用的 Metal、Vulkan 或 DX12 适配器。
在 macOS 上可以使用 Metal，无需窗口。没有可用适配器时，GPU 版本会返回错误；默认 CPU 版本仍可运行。

本机优化可使用：

```sh
RUSTFLAGS="-C target-cpu=native" cargo run --release
```

这个选项按当前 CPU 编译，生成的程序不保证兼容其他 CPU。性能比较应使用相同编译选项。

## wide 的核心用法

阅读 `src/simulation.rs` 的 `simulate_simd`：

1. `f32x8::splat(value)` 把时间步长等常量复制到 8 个 lane。
2. `as_chunks_mut::<8>()` 安全地把切片拆成 `[f32; 8]` 块和不足 8 个元素的尾部。
3. `f32x8::from_array(*chunk)` 载入一组数据，`+`、`-`、`*` 对各 lane 分别运算。
4. 在向量寄存器中完成多步模拟，再用 `to_array()` 写回内存。
5. 尾部使用相同的标量公式更新，粒子数小于 8 时也能正确运行。

`f32x8` 表示 8 个逻辑 lane，不保证任何 CPU 都只用一条机器指令完成运算。
具体指令由目标架构和编译选项决定，例如 AVX、SSE 或 ARM NEON；本例无需 `unsafe`、手动对齐或 nightly SIMD 特性。
位置与速度分别存为连续数组（SoA），便于 SIMD 载入，也可以直接上传到 GPU storage buffer。

三种实现采用相同的更新公式：

```text
acceleration = -position * stiffness
velocity = (velocity + acceleration * timestep) * damping
position += velocity * timestep
```

这是一维阻尼弹簧示例，每个粒子只受自己的回复力影响，不包含粒子之间的相互作用。

## 真正的 GPU 计算

`src/gpu.rs` 创建 compute pipeline、storage buffer 和 uniform buffer。
`src/particles.wgsl` 是实际运行在 GPU 上的程序：一个 invocation 更新一个粒子，每个 workgroup 有 256 个 invocation。
工作组数量向上取整，shader 使用 `arrayLength` 检查越界，因此任意正整数粒子数都能处理，直到设备的缓冲区或工作组上限。
Rust 的 `Settings` 与 WGSL uniform 使用相同的 16 字节字段布局，避免参数重复硬编码。

每次运行都会上传同一份初始状态，提交计算，将结果复制到 staging buffer，再等待 GPU 完成并映射回 CPU。
示例会显示所选适配器；软件适配器的耗时不能当作硬件 GPU 的性能。

## 怎样理解耗时

- 使用 release 构建；CPU 与 GPU 都预热一次，取随后 5 次运行的中位数。
- CPU 耗时只包括计算，初始状态恢复和分配在计时外；使用 `black_box` 保留结果。
- GPU 初始化单独计时；GPU 运行耗时包括上传、提交、执行、同步、回读和构造输出数组，不是纯 shader 耗时。
- 每种实现的最终位置和速度都与标量结果比较；容差为 `1e-4 + 1e-4 * abs(expected)`，并检查非有限值。
- 标量循环可能被 LLVM 自动向量化，`wide` 不承诺固定倍数加速。这里是教学计时，正式评估建议另做统计基准。
- 极小数据量的耗时可能低于计时精度，此时加速比显示为 `N/A`；请增大粒子数或步数再比较。

尝试把步数设为 `1`，再与 `512` 比较：数据量小、运算少时，GPU 的提交和传输成本可能占主导；
大量粒子执行多步计算时，更可能体现 GPU 的吞吐优势。结果依硬件和驱动而异。
真实的 GPU 渲染流程通常让粒子状态留在显存中，后续直接渲染，避免每次回读。
`wide` 适合加速 CPU 上的物理模拟、图像处理及 GPU 数据准备；GPU kernel 的加速由 shader 和 GPU 编程接口负责。
