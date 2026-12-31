# 第 21 章 OpenAPI 文档与 Swagger UI

> **本章目标**
>
> - 用 `utoipa 6` 在编译期为 BookHub 全部 41 个接口生成 OpenAPI 3.1 文档
> - 掌握 `ToSchema`、`IntoParams`、`#[utoipa::path]` 三种派生宏的用法与边界
> - 理解 utoipa 6 对泛型响应（`PageResponse<T>`）的原生支持方式与组件命名
> - 用 `Modify` 钩子注册 Bearer JWT 安全方案，让 Swagger UI 可以直接带令牌调试
> - 挂载 Swagger UI 与 `/api-docs/openapi.json`，并用测试锁定路径、操作与 schema 数量
> - 把文档纳入构建期（MSRV、依赖特性）与接口契约维护流程

本章对应代码：`code/bookhub/src/openapi.rs`、各模块 `dto.rs` 的 `ToSchema`/`IntoParams` 派生、各 `handler.rs` 的 `#[utoipa::path]`、`src/routes.rs`、`tests/openapi.rs`（tag `ch21`）。

---

## 21.1 为什么需要 OpenAPI，为什么选 utoipa

前 20 章里，BookHub 的接口契约散落在章节文字、错误码清单与集成测试里。对于真实团队，还需要一份**机器可读、随时可浏览、可导入 Postman/前端生成器/API 网关**的接口描述——OpenAPI 3.x 是事实标准。

生成 OpenAPI 有两条路线：

| 路线 | 代表 | 特点 |
|---|---|---|
| 运行时从 handler 反射/扫描 | 手写 `#[utoipa::path]` 再导出、或某些框架的插件 | 需要框架深度集成，类型信息可能失真 |
| **编译期派生**（本章） | `utoipa` + `schema` derive | 文档与 Rust 类型同源，字段改名/类型变更会在编译期暴露；生成的是纯数据结构，可序列化成 JSON / YAML |

本章使用 **utoipa 6.0** 与 **utoipa-swagger-ui 10.0**。注意两点依赖细节：

1. utoipa 6 的 `rust-version` 是 **1.88**，因此把 workspace 的 `rust-version` 从 1.85 提升到 1.88（当前工具链 1.101 满足）。提升 MSRV 后 clippy 会开始建议使用 Rust 1.88 稳定的 let-chains，我们把 8 处嵌套 `if let` + `if` 改写成 `if let ... && ...`，例如：

```rust
if let sqlx::Error::Database(db_err) = &err
    && db_err.code().as_deref() == Some("23505")
{
    return AppError::conflict("CATEGORY_TAKEN", "分类名已存在");
}
```

2. `utoipa` 开启 `chrono` 与 `uuid` 特性，才能把 `DateTime<Utc>` 与 `Uuid` 映射成 `string(date-time)` / `string(uuid)`；`utoipa-swagger-ui` 开启 `axum` 与 `vendored` 特性，`vendored` 把 Swagger UI 静态资源打包进依赖，构建时不需要联网下载。

`code/Cargo.toml`：

```toml
[workspace.package]
edition = "2024"
rust-version = "1.88"

[workspace.dependencies]
utoipa = { version = "6", features = ["chrono", "uuid"] }
utoipa-swagger-ui = { version = "10", features = ["axum", "vendored"] }
```

---

## 21.2 数据模型：给 DTO 加 `ToSchema` 与 `IntoParams`

### 21.2.1 请求/响应结构：`ToSchema`

所有出现在请求体、响应体里的 DTO 都派生 `utoipa::ToSchema`。它不会改变任何运行时行为，只是额外实现 `utoipa::ToSchema`，把字段名、类型、可空性、枚举值写进 schema。例如：

```rust
#[derive(Debug, Deserialize, ToSchema)]
pub struct BorrowRequest {
    pub book_id: Uuid,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LoanResponse {
    pub id: Uuid,
    // ... 省略其余字段 ...
    /// 未归还且已过期
    pub is_overdue: bool,
    /// 当前应付罚金：未归还按当前时间实时估算，已归还取结算值
    pub current_fine_cents: i64,
}
```

细节：

- **文档注释会进入 schema 的 `description`**，所以 `LoanResponse` 上的字段注释自动成为字段说明；这是“注释即文档”的正循环。
- `Option<T>` 生成非 required 且 `nullable` 的字段；`String` 生成 `type: string`；`i16/i32/i64` 对应 integer 的 int32/int64 格式。
- `BookSort` 这类枚举也派生 `ToSchema`，schema 会列出 `newest / title_asc / rating_desc` 三个取值。
- `AuditLogResponse.detail: serde_json::Value` 直接派生即可，utoipa 把 `serde_json::Value` 生成为任意 JSON 对象 schema。
- `ErrorResponse` / `ErrorBody` 定义在 `src/error.rs`，专门用于在文档里描述统一错误信封（字段 `code/message/details`），与 `AppError::into_response` 的输出保持一致。

**注意 validator 与 ToSchema 不同步**：`#[validate(range(min = 1, max = 5))]` 只影响运行时校验，不会自动写进 schema。要表达约束，需要在字段注释里写清楚、或在 `#[utoipa::path]` 的响应描述中说明；社区有 `validator-utoipa` 之类的桥接 crate，本章刻意不引入额外依赖，保持“一个约束一个真相来源（validator）”并在文档描述中引用。

### 21.2.2 查询参数结构：`IntoParams`

带 `Query<T>` 提取的查询结构体派生 `IntoParams`，并声明参数位置为 Query：

```rust
#[derive(Debug, Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LoanListQuery {
    pub status: Option<String>,
    /// 仅管理员列表使用；"我的借阅" 会忽略它
    pub user_id: Option<Uuid>,
    pub book_id: Option<Uuid>,
    #[serde(default = "default_page")]
    pub page: u32,
    #[serde(default = "default_page_size")]
    pub page_size: u32,
}
```

这样在 `#[utoipa::path]` 里只需写 `params(LoanListQuery)`，五个查询参数连同类型、可空性、注释一并生成。同样的模式应用在 `BookListQuery`、`HotBooksQuery`、`ReviewListQuery`、`ReservationListQuery`、`AuditLogQuery`。

> 为什么查询结构体同时要 `ToSchema`？`IntoParams` 派生内部会复用字段的 schema 描述；给结构体同时加两个派生最省心。

---

## 21.3 接口注解：`#[utoipa::path]`

`#[utoipa::path(...)]` 挂在 handler 函数上（不影响函数签名与运行），描述方法、路径、标签、参数、请求体、响应与安全要求。以最复杂的借书接口为例：

```rust
#[utoipa::path(
    post,
    path = "/api/v1/loans",
    tag = "loans",
    security(("bearer_auth" = [])),
    request_body = BorrowRequest,
    params((
        "Idempotency-Key" = Option<String>,
        Header,
        description = "幂等键（1~64 位字母/数字/连字符/下划线）；网络重试时复用同一个值，服务端会重放首次响应"
    )),
    responses(
        (status = 201, description = "借阅创建成功（重放时带 Idempotent-Replayed: true）", body = LoanResponse),
        (status = 401, description = "未认证", body = crate::error::ErrorResponse),
        (status = 403, description = "账号被禁用（USER_DISABLED）", body = crate::error::ErrorResponse),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "业务冲突：NO_AVAILABLE_COPY / LOAN_LIMIT_EXCEEDED / ...", body = crate::error::ErrorResponse),
    )
)]
pub async fn borrow(/* ... */) -> Result<(StatusCode, Json<LoanResponse>), AppError> {
```

要点：

1. **路径语法**：utoipa 的 `path = "/api/v1/loans/{id}/return"` 与 Axum 0.8 的 `{id}` 占位符写法一致，可以直接照抄路由字符串。同一路径多个方法（如 `/api/v1/books` 的 GET 与 POST）分别写在两个 handler 上，utoipa 会自动合并到同一个 Path Item。
2. **路径参数显式声明**：`params(("id" = Uuid, Path, description = "借阅 id"))`。我们**没有**开启 utoipa 的 `axum_extras` 自动推断特性，而是显式写出参数——少一层魔法，生成的参数定义更可控（配合 `IntoParams` 的查询结构体可混写：`params(("book_id" = Uuid, Path, description = "图书 id"), ReviewListQuery)`）。
3. **安全要求**：需要登录的接口写 `security(("bearer_auth" = []))`，引用 21.5 节注册的安全方案；公开接口（图书列表/详情、热门榜、评价列表、作者分类、健康检查、认证入口）不写。
4. **204 响应不带 body**：`(status = 204, description = "删除成功")`，不能写 `body`。
5. **Multipart 上传**：封面上传不是 JSON，用 `request_body(content = String, content_type = "multipart/form-data", description = "表单字段 file：...")` 覆盖默认的 JSON 内容类型，并在描述中写明文件字段名与大小/格式限制。
6. **健康检查**：`/health/live` 与 `/health/ready` 也在文档中，返回体是固定的 `serde_json::Value`，用 `description` 说明字段即可。

41 个操作分布在所有模块的 handler 上：认证 5、作者 5、分类 5、图书 7、副本 3、借阅 5、评价 4、预约 4、审计 1、健康 2。为减少样板，错误响应统一用完全限定路径 `body = crate::error::ErrorResponse`，不需要每个 handler 文件再 `use` 一次。

---

## 21.4 泛型响应 `PageResponse<T>` 在 utoipa 6 中的处理

分页响应是泛型结构：

```rust
#[derive(Debug, Serialize, ToSchema)]
pub struct PageResponse<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: u32,
    pub page_size: u32,
}
```

utoipa 6 引入了 `ComposeSchema`，**泛型结构体直接派生 `ToSchema` 即可**，在 `body` 里写具体实例化：

```rust
responses((status = 200, description = "借阅分页列表", body = crate::pagination::PageResponse<LoanResponse>))
```

（旧版 utoipa 需要 `#[aliases(LoanPage = PageResponse<LoanResponse>)]` 手工声明别名；6.0 已移除 `aliases` 属性，用 `ComposeSchema` 原生组合，`#[aliases]` 会直接报 “cannot find attribute”。）

在 `ApiDoc` 的 `components(schemas(...))` 里我们登记了 `PageResponse<BookResponse>` 作为代表；其余实例化由路径引用时自动生成。启动真实服务后导出的文档里可以看到 5 个具名组件：

```text
PageResponse_AuditLogResponse
PageResponse_BookResponse
PageResponse_LoanResponse
PageResponse_ReservationResponse
PageResponse_ReviewResponse
```

名字规则是 `泛型名_类型参数名`，测试里用 `schemas.keys().any(|k| k.starts_with("PageResponse"))` 做宽松断言，避免过度耦合具体命名格式。

---

## 21.5 根文档 `ApiDoc` 与安全方案

`src/openapi.rs` 用派生宏汇总所有信息：

```rust
pub struct SecurityAddon;

impl utoipa::Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "bearer_auth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("JWT")
                        .description(Some("`Authorization: Bearer <access_token>`"))
                        .build(),
                ),
            );
        }
    }
}

#[derive(OpenApi)]
#[openapi(
    info(title = "BookHub API", version = "0.1.0", description = "图书借阅系统 BookHub 的 HTTP API 文档：..."),
    paths(
        crate::routes::live,
        crate::routes::ready,
        crate::modules::users::handler::register,
        // ... 全部 41 个操作 ...
    ),
    components(schemas(
        crate::error::ErrorResponse,
        crate::error::ErrorBody,
        crate::pagination::PageResponse<crate::modules::books::dto::BookResponse>,
        // ... 其余 DTO schema ...
    )),
    modifiers(&SecurityAddon)
)]
pub struct ApiDoc;
```

- `#[derive(OpenApi)]` 生成 `ApiDoc::openapi() -> utoipa::openapi::OpenApi`，导出的是 OpenAPI **3.1.0**；
- `paths(...)` 显式列出所有 handler（排序清晰、漏加会体现在测试的数量断言里）；每个被列出的函数必须带 `#[utoipa::path]`；
- `components(schemas(...))` 手工登记需要出现在 `#/components/schemas` 的模型，保证前端生成器一次性拿到完整 schema；
- **安全方案**用 `Modify` 钩子注册：utoipa 的 `SecurityAddon` 教程范式是在 `modify` 里向 `components.security_schemes` 插入 `bearer_auth`（HTTP Bearer，`bearerFormat: JWT`）。这里用到了 utoipa 6 的类型名 `HttpAuthScheme::Bearer`（旧版是 `Http::Bearer`）。注册后，Swagger UI 右上角出现 **Authorize** 按钮，填入 access token 即可调试需要登录的接口。

---

## 21.6 挂载 Swagger UI 与导出 JSON

`src/routes.rs` 在最终 Router 上合并 Swagger UI：

```rust
use utoipa::OpenApi as _;

Router::new()
    .route("/health/live", get(live))
    .route("/health/ready", get(ready))
    .nest("/api/v1", api_v1)
    .nest_service("/uploads", ServeDir::new(uploads_dir))
    // Swagger UI 与 OpenAPI JSON 导出（无需鉴权，仅只读文档）
    .merge(
        utoipa_swagger_ui::SwaggerUi::new("/swagger-ui")
            .url("/api-docs/openapi.json", crate::openapi::ApiDoc::openapi()),
    )
    // ... 全局 layer：Trace / RequestId / CORS / Compression / Timeout / BodyLimit ...
```

- `SwaggerUi::new("/swagger-ui")` 提供 UI 页面与静态资源；`.url("/api-docs/openapi.json", openapi)` 同时注册一个返回 OpenAPI JSON 的路由，并让 UI 指向它；
- 这两个路径**不经过** `/api/v1` 里的限流、审计、幂等中间件（它们属于 `api_v1` 的 `route_layer`），但会经过全局 `TraceLayer`/`CORS`/`RequestId` 等外层 layer；
- 文档接口是否公开取决于部署环境：内网服务通常直接公开；公网可以在网关层对 `/swagger-ui`、`/api-docs` 做 IP 白名单或加一层 `AdminUser` 鉴权；
- `/api-docs/openapi.json` 可以直接导入 Postman / Apifox / 前端 `openapi-typescript` 等工具生成类型安全客户端。

---

## 21.7 测试与实机验证

`tests/openapi.rs` 三个用例不依赖数据库（`test_state()` 的惰性连接池即可）：

1. **`openapi_document_lists_all_endpoints_and_schemas`**
   - 请求 `/api-docs/openapi.json` 得到 200 与 JSON；
   - 校验 `openapi == "3.1.0"`、`info.title == "BookHub API"`、`info.version == "0.1.0"`；
   - **27 个唯一路径、41 个操作**：OpenAPI 把同一路径的多个方法合并在一个 Path Item 下，因此按 path 统计是 27，按 HTTP 方法求和是 41——这个数字同时防住了“新增接口忘记加注解”和“删除接口忘记清理注解”；
   - `/api/v1/loans` 的 POST 声明了 `Idempotency-Key` 请求头（`in: header`）与 `bearer_auth` 安全要求；
   - `components.schemas` 包含 `BookResponse`、`LoanResponse`、`ErrorResponse`、`RegisterRequest` 以及 `PageResponse*` 泛型组件；`BookResponse.properties.available_copies` 存在；
   - `securitySchemes.bearer_auth` 为 `scheme: bearer`、`bearerFormat: JWT`。
2. **`swagger_ui_is_served`**：`GET /swagger-ui/` 返回 200、`text/html`，页面包含 `swagger` 字样。
3. **`swagger_ui_assets_and_openapi_url_are_configured`**：`/swagger-ui` 无斜杠时重定向或 200；`/swagger-ui/swagger-initializer.js` 返回 200 且内容包含 `/api-docs/openapi.json`，证明 UI 指向导出 JSON。

除了测试，还实际启动二进制验证了一遍：

```bash
cd code/bookhub
BOOKHUB__APP__PORT=3999 ../target/debug/bookhub
curl -s http://127.0.0.1:3999/api-docs/openapi.json | head -c 200
curl -o /dev/null -w "%{http_code}\n" http://127.0.0.1:3999/swagger-ui/
```

实测导出文档包含 27 条路径、39 个 schema，Swagger UI 返回 200。顺带发现并修正了一个历史文档错误：`config` 0.15 的 `Environment::with_prefix("BOOKHUB").separator("__")` 实际要求环境变量写成 `BOOKHUB__APP__PORT`（前缀后也是双下划线），原先 `BOOKHUB_APP__PORT` 的示例并不生效——第 11 章正文、`config/default.toml` 注释与 `.env.example` 已一并更正（单独的修复提交 `291409c`）。

---

## 21.8 C++ 对照

| 概念 | C++ 常见做法 | 本章 Rust / utoipa 实现 |
|---|---|---|
| 文档生成 | 手写 YAML/JSON，或 swagger-codegen 运行时注解、Doxygen 注释 | 过程宏在编译期根据类型生成 OpenAPI，类型与文档同源 |
| 结构体反射 | C++ 没有标准反射，常靠宏表 (X-macro) 注册字段 | `#[derive(ToSchema)]` 派生宏读取字段与注释，等价于编译期反射 |
| 查询参数 | 手动列出 query key 与校验 | `#[derive(IntoParams)] #[into_params(parameter_in = Query)]` 从结构体字段生成参数 |
| 泛型/模板 | 模板实例化在文档中很难表达，通常手写多个 DTO | utoipa 6 `ComposeSchema` 原生组合泛型，`PageResponse<T>` 自动展开为 `PageResponse_LoanResponse` 等 |
| 鉴权声明 | 在 YAML 里手写 securitySchemes 与全局 security | `Modify` 钩子（类似插件）注册 `bearer_auth`，各 handler 用 `security(("bearer_auth" = []))` 引用 |
| 文档服务 | 单独部署 Swagger UI 静态站点，手工同步 spec 文件 | `SwaggerUi::new(...).url(...)` 直接把 UI 与 JSON 路由合并进 Axum Router，`vendored` 静态资源随二进制发布 |

---

## 21.9 常见坑

1. **utoipa 6 要求 Rust 1.88+**：依赖声明会强制工具链下限；提升 workspace `rust-version` 后要重新跑一遍 clippy（新 MSRV 会解锁新的建议，如 let-chains 合并 `if`）。
2. **忘记 `chrono` / `uuid` 特性**：`DateTime<Utc>`、`Uuid` 字段会报未实现 `ToSchema`/`ComposeSchema`；在 workspace 依赖里开启对应 feature 即可。
3. **查询参数结构忘记 `IntoParams`**：`params(LoanListQuery)` 编译失败；同时要注意 `#[into_params(parameter_in = Query)]` 明确位置。
4. **旧版 `#[aliases]` 语法已不适用**：utoipa 6 泛型直接派生 `ToSchema`，`body` 里写 `PageResponse<LoanResponse>`；组件名自动生成为 `PageResponse_LoanResponse`。
5. **`Http::Bearer` 改名为 `HttpAuthScheme::Bearer`**：安全方案代码按 6.x API 写，抄旧教程会编译失败。
6. **handler 上的 `#[utoipa::path]` 与真实路由不一致**：路径写错不会编译报错，只会让文档和实际路由脱节。测试里校验路径列表与数量、把 `/api-docs/openapi.json` 加入 CI 冒烟（第 28 章），能显著降低漂移风险；更严格的做法是写测试遍历 OpenAPI paths 并用 `Router` 实际请求校验存在性。
7. **漏掉 `security(...)`**：公开接口与需登录接口在文档里没有区别，前端联调时容易踩 401。逐接口对照 `AdminUser` / `AuthUser` 提取器补全。
8. **`validator` 约束不自动进 schema**：`rating: 1~5`、`page_size: 1~50` 这类规则要写进字段注释或响应描述；上线前让文档评审把它与校验代码对照一遍。
9. **把 204 写成带 body、或给 multipart 写成 JSON**：违反 OpenAPI 规范或误导客户端生成器；204 不写 `body`，文件上传用 `content_type = "multipart/form-data"`。
10. **`SwaggerUi` 文档路由暴露敏感内部接口**：文档会列出全部路径和字段；生产环境按需在网关加权限或关闭 `/swagger-ui`（可做成配置开关）。
11. **文档中文乱码/注释丢失**：字段与 handler 的文档注释会被采集，保持 `///` 注释在中文字符串外正常书写即可；忘记给结构体字段写注释则 schema 没有描述。

---

## 21.10 小结与练习

本章让 BookHub 的 API 契约“可浏览、可调试、可导出”：

- 为全部 DTO 派生 `ToSchema`、查询结构体派生 `IntoParams`，给 41 个操作（27 条路径）挂上 `#[utoipa::path]`，错误响应统一引用 `ErrorResponse`；
- 使用 utoipa 6 的泛型组合生成 `PageResponse_LoanResponse` 等分页 schema，通过 `Modify` 注册 `bearer_auth`（HTTP Bearer JWT）安全方案；
- 在 `routes.rs` 合并 `SwaggerUi`，提供 `/swagger-ui/` 与 `/api-docs/openapi.json`；
- 测试锁定 OpenAPI 版本、路径/操作数量、幂等头参数、安全方案与 Swagger UI 资源，实机启动验证 27 路径 / 39 schema / UI 200；
- 处理了 MSRV 升级带来的 let-chains clippy 调整，并顺带修正了第 11 章遗留的环境变量覆盖示例（`BOOKHUB__SECTION__KEY`）。

**练习**

1. 给 `BookResponse`、`LoanResponse` 的若干字段加 `#[schema(example = ...)]`，让 Swagger UI 的示例更直观。
2. 使用 `utoipa` 的 `yaml` 特性导出 `/api-docs/openapi.yaml`，并在测试里校验 YAML 可解析。
3. 编写一个更严格的契约测试：遍历 OpenAPI 中的所有 paths，把 `{param}` 替换为合法样例值（如 UUID），确认 Router 对每个操作都返回非 404 的路由匹配（可接受 401/400 等业务状态码）。思考如何避免触发限流/写操作副作用。
4. 给 OpenAPI 文档增加 `servers` 与 `tags` 元数据（为 tags 写中文描述），让 Swagger UI 分组更清晰。
5. 为 `POST /api/v1/loans` 的 `201` 响应增加响应头文档（`Idempotent-Replayed`），并给 `429` 响应标注 `Retry-After` 头（提示：utoipa 的 `response` 支持 `headers(...)` 语法）。
6. 思考题：为什么文档测试断言的是“27 条路径 + 41 个操作”而不是单纯断言“路径数 > 30”？如果团队把 `#[utoipa::path]` 放在辅助函数上而不是 handler 上，`paths(...)` 列表会出现什么问题？

下一章进入可观测性：结构化 JSON 日志、Prometheus 指标、OpenTelemetry 链路追踪与健康检查体系，让生产环境的 BookHub 可观测、可告警。
