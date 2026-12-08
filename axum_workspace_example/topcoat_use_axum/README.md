# Topcoat × Axum × TypeScript 用户工作台

一个可以直接在浏览器中使用的用户管理示例：Topcoat 负责服务端页面和原生运行时交互，
TypeScript 负责异步 CRUD、操作反馈和浏览器功能，Axum 负责 JSON API。
TypeScript 编译成浏览器可执行的 JavaScript，再通过 Topcoat 的资源包加载。
不需要 CDN 或额外的前端开发服务器。

## 启动

先安装 Rust 和 Bun，确保 `cargo`、`bun` 在 PATH 中。`cargo build` 的构建脚本会自动
按 `bun.lock` 安装 TypeScript、React 和前端依赖、执行严格类型检查并打包前端入口。
首次安装前端依赖需要访问包仓库，依赖缓存就绪后可以离线构建。

```sh
cargo build -p topcoat_use_axum
cargo run -p topcoat_use_axum
```

打开 <http://127.0.0.1:3000/users> 体验交互工作台；空目录可点击“载入 8 位示例用户”查看卡片、分页与批量操作。
默认监听 `127.0.0.1:3000`，通过 `HOST` 和 `PORT` 环境变量修改。

单独检查或构建 TypeScript：

```sh
bun install --frozen-lockfile
bun run typecheck
bun run build
```

`bun run build` 输出到 `dist/app.js`；Cargo 构建输出到自己的 `OUT_DIR/app.js`。
修改 `frontend/` 后重新执行 `cargo run`，会自动重新检查并构建前端。

## React Router 多页面工作区

打开 <http://127.0.0.1:3000/react>，或点击侧栏“React 工作区”。使用 `react-router` 的
`BrowserRouter`、嵌套路由、`Outlet`、`NavLink`、动态参数和 URL 搜索参数：

| 页面 | 地址 | 功能 |
| --- | --- | --- |
| 工作区概览 | `/react` | 从 Axum API 读取用户总数与邮箱域名统计 |
| 用户列表 | `/react/users?q=关键词` | 真实用户、刷新、搜索；查询条件保存在 URL 中 |
| 用户详情 | `/react/users/1` | 根据动态参数读取单个用户，包含加载、错误与重试状态 |
| 交互调色板 | `/react/palette` | react-colorful 颜色选择、名称预览、计数与重置 |
| 未知路径 | `/react/任意未知路径` | React 404 页面与返回入口 |

Rust 为 `/react` 和 `/react/{*react_path}` 提供同一页面入口，因此深层链接可以直接打开、刷新。
React 工作区内部由 React Router 管理历史记录；进入和离开工作区使用完整页面导航。
此入口不加载 Topcoat 浏览器运行时，避免两个路由系统同时处理浏览器前进、后退。
其他 Topcoat 页面继续使用原来的运行时与导航。

验证时先在 `/users` 创建用户或载入示例数据，再到 React 列表搜索、打开详情；检查返回列表后
查询条件保留、前进后退正常，并直接刷新 `/react/users/1` 和 `/react/palette`。
用户数据仍保存在 Rust 进程内存中，重启后清空。

## React 与第三方组件验证

打开 <http://127.0.0.1:3000/guide>，页面顶部包含 React 实时预览实验台：

- React 与 React DOM：使用 TSX、`createRoot` 和 `useState` 渲染独立交互区域。
- `react-colorful`：实际导入 `HexColorPicker` 和 `HexColorInput`，支持拖动选色与十六进制输入。
- 拖动颜色面板、输入 `#5365c9` 或点击预设颜色，检查色块、边框和色值同步变化。
- 修改预览名称、点击“点击体验 React +1”，检查名称和计数立即更新；“重置演示”恢复初始状态。
- 在“用户管理”和“功能与接口”之间导航，以及使用浏览器前进/后退，检查 React 区域能重新挂载，计数一次点击只增加 1。

`frontend/react-demo.tsx` 负责 React 组件和挂载清理。TypeScript 通过第三方库自带类型与
`@types/react`、`@types/react-dom` 检查 TSX。Bun 将 React、React DOM、`react-colorful`
及业务代码一起打入 `app.js`，由现有 Rust/Topcoat 资源管线提供，浏览器不需要访问 npm 或 CDN。
Topcoat 导航会更新文档头部；示例会在 React 重新挂载时恢复颜色选择器注入的样式，避免返回页面后面板失去样式。
部署方式仍是复制 Rust 二进制和配套资源目录，运行时不需要 Node.js 或 Bun。

## TypeScript 的交互职责

- 异步创建与保存：拦截用户表单，分别调用 `POST /api/users` 和 `PUT /api/users/{id}`，
  无需整页刷新。创建成功后清空表单，支持继续添加，并提供新用户详情链接。
- 异步删除：在 Topcoat 展示删除确认后调用 `DELETE /api/users/{id}`，原地显示删除结果。
- 状态与错误：请求期间禁用重复提交；失败时恢复按钮并保留输入；成功与失败都有可读提示。
- 邮箱复制：在用户详情页使用 Clipboard API，一键复制邮箱。
- CSV 导出：调用 `GET /api/users`，按当前姓名或邮箱筛选条件导出 UTF-8 CSV；
  处理引号、换行和电子表格公式前缀。
- 键盘快捷键：在非输入区域按 `/` 聚焦搜索框。

`frontend/api.ts` 定义用户类型、检查返回数据，并集中处理 JSON 请求和 HTTP 错误。
`frontend/app.ts` 通过事件委托接入 Topcoat 输出的 `data-*` 标记，
并监听新插入的控件，兼容 Topcoat 的页面导航与 shard 局部更新。
成功写入后会触发 Topcoat 0.12.1 的预取失效事件，避免返回列表时复用写入前的页面。
TypeScript 更新表单时派发 `input` 事件，让 Topcoat signal 的预览保持同步。

## Topcoat 的前端职责

| 功能 | 使用的 Topcoat 能力 | 页面表现 |
| --- | --- | --- |
| 服务端页面 | `#[page]`、`view!` | 首次请求直接返回完整 HTML，包含当前用户数据 |
| 嵌套布局 | `#[layout]`、`Slot` | 全站侧栏、导航、页脚；用户页面额外带面包屑 |
| 复用组件 | `#[component]` | 页面标题、统计卡片、用户表格、编辑表单、删除确认 |
| 客户端状态 | `signal`、`$(...)`、`@input`、`:value` | 输入姓名与邮箱时，名片实时预览，无需请求服务器 |
| 局部渲染 | `#[shard]`、服务端 signal 追踪 | 输入搜索内容时，只重新渲染用户目录 |
| 浏览器交互 | `signal`、`@click`、`:hidden` | 删除前显示确认与取消按钮 |
| 页面导航 | `link`、`data-topcoat-link` | 导航时预取并更新页面，支持浏览器前进与后退 |
| 表单处理 | `Form<T>`、POST 页面、303 跳转 | 普通表单回退、服务端校验与结果提示 |
| 静态资源 | `asset!`、`AssetBundle`、`RuntimeLayer` | 提供 CSS、Topcoat 运行时和编译后的 TypeScript 模块 |

页面包含桌面与手机布局、空数据提示、无搜索结果提示、表单错误提示、
键盘焦点样式与跳转到内容链接。用户数据由 `view!` 转义后输出。

普通链接、搜索提交和 CRUD 表单在禁用 JavaScript 时也可使用；
Topcoat 的 signal 预览、shard 搜索、删除确认展开和页面导航由其浏览器运行时驱动。
TypeScript 还为 `/users` 提供完整的交互工作台：

- 卡片 / 列表切换，彩色头像、悬停效果、选中高亮、加载骨架和弹窗动画；支持减少动态效果的系统设置。
- 即时搜索、邮箱域名分类、四种排序、每页 6 / 12 位及分页；视图和每页数量保存在浏览器中。
- 总用户数、匹配数和选中数同步变化；按 `/` 聚焦搜索。
- 快速添加 / 编辑弹窗，姓名和邮箱实时预览、字段校验、完整度进度条、保存状态及失败重试。
- 单项 / 本页选择，跨页保留选择，确认后批量删除；失败项保留选择，可单独重试。
- 按当前搜索与邮箱分类导出全部匹配结果，保留排序；导出不受当前分页限制。
- 空目录可点击“载入 8 位示例用户”体验效果。此按钮实际调用新增 API，数据与后端共享，重启后清空。

目录首次同步成功后显示交互视图；同步失败时保留 Topcoat 服务端列表，并提供重新同步按钮。
“刷新”会重新读取 API，反映其他页面或客户端的修改。
异步表单保存、详情页删除、复制邮箱及提示消息也由 TypeScript 实现。
禁用 JavaScript 时，删除区域显示独立的“确认删除用户”提交按钮。

## 页面与 CRUD 对应关系

| 操作 | Topcoat 页面 | Topcoat 表单请求 | 对应 Axum API |
| --- | --- | --- | --- |
| 概览 | `GET /` | — | `GET /api/users` |
| 新增 | `GET /users/new` | `POST /users/create` | `POST /api/users` |
| 列表 / 搜索 | `GET /users?q=…` | 搜索提交 GET / shard 更新 | `GET /api/users` |
| 详情 | `GET /users/{id}` | — | `GET /api/users/{id}` |
| 编辑 | `GET /users/{id}/edit` | `POST /users/{id}/edit` | `PUT /api/users/{id}` |
| 删除 | 详情页中的确认表单 | `POST /users/{id}/delete` | `DELETE /api/users/{id}` |
| 功能说明 | `GET /guide` | — | — |

Topcoat 页面读取与普通表单通过进程内 Tower `oneshot` 调用同一个 Axum Router；
启用 TypeScript 时，保存与删除通过浏览器 `fetch` 调用外部 JSON API。
这些入口复用现有处理函数、输入校验、状态码与共享存储。
内部调用使用 Axum 的相对路径 `/users`；外部 JSON 请求仍使用 `/api/users`。
服务端搜索由 Topcoat 在列表结果上执行；交互工作台读取 API 后在浏览器内即时筛选，
支持姓名或邮箱，不区分大小写。快速编辑使用 `PUT`，快速添加与示例数据使用 `POST`，
批量删除逐项使用 `DELETE /api/users/{id}`，每项都按实际返回结果更新界面。

Topcoat 启用 `tower` feature；`StripPrefixLayer` 通过 Topcoat Router builder
注册，仅剥离 API 路由的 `/api` 前缀。`RuntimeLayer` 最后注册，以支持页面和 shard 更新。

## JSON API

| 操作 | HTTP 方法 | Topcoat 路径 | Axum 路径 | 处理函数 | 成功状态码 |
| --- | --- | --- | --- | --- | --- |
| 新增 | POST | `/api/users` | `/users` | `create_user` | 201 |
| 查询列表 | GET | `/api/users` | `/users` | `list_users` | 200 |
| 查询单个 | GET | `/api/users/{id}` | `/users/{id}` | `get_user` | 200 |
| 更新 | PUT | `/api/users/{id}` | `/users/{id}` | `update_user` | 200 |
| 删除 | DELETE | `/api/users/{id}` | `/users/{id}` | `delete_user` | 204 |

所有处理函数共享内存中的用户数据，重启后清空。用户 ID 自动递增，
删除后不会复用。新增、更新都需要 JSON 中的 `name` 和 `email`；
字段会去除两端空白，空字符串返回 400。查询、更新、删除不存在的用户返回 404。
`PUT` 同时更新两个字段。新增响应带有指向新用户的 `Location` 响应头。

在新启动的服务上依次执行以下命令，也可以在浏览器页面与 API 之间交叉操作，验证共享数据：

```sh
curl -i -X POST http://127.0.0.1:3000/api/users \
  -H 'Content-Type: application/json' \
  -d '{"name":"Alice","email":"alice@example.com"}'

curl -i http://127.0.0.1:3000/api/users

curl -i http://127.0.0.1:3000/api/users/1

curl -i -X PUT http://127.0.0.1:3000/api/users/1 \
  -H 'Content-Type: application/json' \
  -d '{"name":"Alice Updated","email":"updated@example.com"}'

curl -i -X DELETE http://127.0.0.1:3000/api/users/1

curl -i http://127.0.0.1:3000/api/users/1
```

最后一次查询应返回 404，表明删除已经生效。

## 源码与资源

- `src/main.rs`：Axum CRUD、共享内存存储、Topcoat 路由与运行时装配。
- `src/frontend.rs`：Topcoat 页面、布局、组件、signal、搜索 shard、表单动作及进程内 API 适配。
- `src/styles.css`：本地样式、响应式布局和无障碍显示规则。
- `frontend/api.ts`：类型明确的 JSON API 客户端与响应校验。
- `frontend/app.ts`：异步表单、删除反馈、提示、复制、CSV 导出与快捷键。
- `frontend/directory.ts`：交互目录状态、卡片与表格、搜索分类、排序分页、批量操作及 Topcoat 导航后的挂载清理。
- `frontend/editor.ts`：快速编辑弹窗、实时校验与预览、异步保存及批量删除确认。
- `frontend/react-demo.tsx`：React 与 react-colorful 颜色选择器、实时预览及导航后的挂载清理。
- `frontend/react-router.tsx`：BrowserRouter、嵌套路由、React 工作区挂载与清理。
- `frontend/react-pages.tsx`：共享布局、概览、用户列表、动态详情与 React 404 页面。
- `build.rs`：自动安装锁定的前端依赖、执行类型检查并构建浏览器模块。
- `package.json`、`bun.lock`、`tsconfig.json`：前端依赖与严格类型检查配置。

开发时，启动程序通过 Topcoat 官方 `Bundler` 扫描当前二进制中的资源声明，
在二进制旁的独立目录 `topcoat-use-axum-assets` 生成资源包，然后由 Topcoat 提供访问。
资源包含本地样式、Topcoat 运行时和构建时生成的 `atelier-<hash>.js`，
启动服务时无需下载浏览器依赖。

部署时，将同一次构建生成的二进制与资源目录一起复制，设置
`TOPCOAT_ASSET_DIR=/部署路径/topcoat-use-axum-assets`，程序会直接加载该目录，
无需访问开发机上的源码、Cargo registry、Bun 或 TypeScript 编译器。
该示例使用 Topcoat 0.12.1 的实验性浏览器运行时。
