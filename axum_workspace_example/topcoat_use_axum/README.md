# Topcoat × Axum 用户工作台

一个可以直接在浏览器中使用的用户管理示例：Topcoat 负责前端页面与交互，
Axum 负责 JSON CRUD API。无需编写 JavaScript，也不需要 npm、CDN 或额外前端开发服务器。

## 启动

```sh
cargo build -p topcoat_use_axum
cargo run -p topcoat_use_axum
```

打开 <http://127.0.0.1:3000>。可以新建用户、搜索、查看详情、编辑和确认删除。
默认监听 `127.0.0.1:3000`，通过 `HOST` 和 `PORT` 环境变量修改。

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
| 表单处理 | `Form<T>`、POST 页面、303 跳转 | 服务端校验、失败时保留输入、成功后提示结果 |
| 静态资源 | `asset!`、`AssetBundle`、`RuntimeLayer` | 本地打包并提供 CSS 和 Topcoat 浏览器运行时 |

页面包含桌面与手机布局、空数据提示、无搜索结果提示、表单错误提示、
键盘焦点样式与跳转到内容链接。用户数据由 `view!` 转义后输出。

普通链接、搜索提交和 CRUD 表单在禁用 JavaScript 时也可使用；
实时预览、输入即搜索、删除确认展开和无整页刷新导航需要浏览器运行时。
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

Topcoat 页面通过进程内 Tower `oneshot` 调用同一个 Axum Router，
复用现有处理函数、输入校验、状态码与共享存储，不需要请求自己的 HTTP 端口。
内部调用使用 Axum 的相对路径 `/users`；外部 JSON 请求仍使用 `/api/users`。
搜索由 Topcoat 在列表结果上执行，支持姓名或邮箱，不区分大小写。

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

开发时，启动程序通过 Topcoat 官方 `Bundler` 扫描当前二进制中的资源声明，
在二进制旁的独立目录 `topcoat-use-axum-assets` 生成资源包，然后由 Topcoat 提供访问。
只使用本地资源，启动时无需下载浏览器依赖。

部署时，将同一次构建生成的二进制与资源目录一起复制，设置
`TOPCOAT_ASSET_DIR=/部署路径/topcoat-use-axum-assets`，程序会直接加载该目录，
无需访问开发机上的源码与 Cargo registry。该示例使用 Topcoat 0.12.1 的实验性浏览器运行时。
