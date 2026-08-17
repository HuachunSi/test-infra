# base-test-support

arag 工作空间的共享测试基础设施。

基于 [testcontainers](https://crates.io/crates/testcontainers) 在集成测试中启动
PostgreSQL、Qdrant 和 RustFS 容器。每个模块通过 [`OnceLock`] 缓存单例，
同一进程中的所有测试共享同一个容器实例。

## 模块

| 模块 | 入口函数 | 说明 |
|------|---------|------|
| [`pg`] | [`pg::db()`] / [`pg::store()`] | PostgreSQL 容器 —— 自动运行迁移、填充测试用户 |
| [`qdrant`] | [`qdrant::container()`] | Qdrant 向量数据库 —— gRPC + REST 端点 |
| [`rustfs`] | [`rustfs::container()`] | RustFS S3 兼容存储 —— S3 API + admin API |

## 使用

```toml
# Cargo.toml
[dev-dependencies]
base-test-support = { path = "../base-test-support" }
```

### PostgreSQL

```rust
use base_test_support::pg;

#[tokio::test]
async fn test_with_db() {
    // 获取共享容器的引用（首次调用时自动启动）
    let db = pg::db().await;

    // 使用连接 URL 创建 SeaORM DatabaseConnection
    let conn = sea_orm::Database::connect(&db.url).await?;

    // 或直接获取预配置的 PostgresStore（最多 2 个连接，避免耗尽连接池）
    let store = pg::store().await;
    store.execute_raw("SELECT 1").await?;
}
```

容器启动时自动运行 `deploy/migrations/` 中的 SQL 迁移脚本，并填充 3 个测试用户：

| 用户 ID | 邮箱 |
|---------|------|
| `00000000-0000-0000-0000-000000000001` | `test-{id}@test.com` |
| `00000000-0000-0000-0000-000000000002` | `test-{id}@test.com` |
| `00000000-0000-0000-0000-000000000003` | `test-{id}@test.com` |

### Qdrant

```rust
use base_test_support::qdrant;

#[tokio::test]
async fn test_with_qdrant() {
    let qdrant = qdrant::container().await;

    // gRPC 端点（qdrant-client 使用）
    let client = qdrant_client::Qdrant::from_url(&qdrant.grpc_url)
        .build()?;

    // REST API 端点（HTTP 管理操作）
    let collections = reqwest::get(format!("{}/collections", qdrant.rest_url))
        .await?;
}
```

容器配置与 `docker-compose.yml` 一致（gRPC 端口 6334，`shm_size` 256 MiB）。
如果 Docker 不可用，可使用 [`qdrant::try_container()`] 获取 `Option` 而非 panic。

### RustFS

```rust
use base_test_support::rustfs;

#[tokio::test]
async fn test_with_rustfs() {
    let rustfs = rustfs::container().await;

    // 默认凭据：rustfsadmin / rustfsadmin
    let config = aws_sdk_s3::Config::builder()
        .endpoint_url(&rustfs.s3_endpoint)
        .credentials_provider(
            aws_credential_types::Credentials::new(
                &rustfs.access_key, &rustfs.secret_key, None, None, "rustfs",
            )
        )
        .force_path_style(true)
        .behavior_version_latest()
        .build();

    // admin 端点（桶使用量统计等）
    let usage = reqwest::get(format!("{}/admin/bucket", rustfs.admin_endpoint))
        .await?;
}
```

## 容器生命周期

所有容器在首次访问时启动，测试进程退出时通过 `atexit` 自动清理
（`docker rm -f <id>`）。无论测试是否 panic，容器都会被移除。

每个容器支持并行测试安全 —— 多个测试可以同时持有 `&'static` 引用，
底层连接池（PostgreSQL）或 HTTP/2 连接（Qdrant）处理并发。

## 前提条件

- **Docker**：运行容器所必需
- 首次运行时 testcontainers 会自动拉取以下镜像：
  - `postgres:latest`
  - `qdrant/qdrant:v1.18`
  - `rustfs/rustfs:1.0.0-beta.8`

## 许可

MIT / Apache-2.0
