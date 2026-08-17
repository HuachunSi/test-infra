//! test-infra -- arag 工作空间的共享测试基础设施。
//!
//! 提供基于 testcontainers 的辅助工具，用于在集成测试中启动 PostgreSQL、
//! Qdrant 和 RustFS 容器。每个模块都暴露一个基于 [`OnceLock`] 的单例，
//! 确保同一进程中的所有测试共享同一个容器实例。
//!
//! ## 公共模块
//!
//! | 模块 | 描述 |
//! |--------|-------------|
//! | [`pg`] | [`PostgresContainer`](pg::PostgresContainer) — 通过 testcontainers 启动 PostgreSQL，运行 `deploy/migrations/` 中的迁移脚本，并填充测试用户。同时提供 [`PostgresStore`](pg::PostgresStore) 用于基于 SeaORM 的数据库访问。 |
//! | [`qdrant`] | [`QdrantContainer`](qdrant::QdrantContainer) — 通过 testcontainers 启动 Qdrant 向量数据库。 |
//! | [`rustfs`] | [`RustfsContainer`](rustfs::RustfsContainer) — 通过 testcontainers 启动 RustFS S3 兼容存储，支持 admin API 用于桶级别指标。 |
//!
//! ## 内部模块
//!
//! - `cleanup` — 基于 `atexit` 的 Docker 容器清理（由各容器自动注册，不属于公共 API）。

mod cleanup;
pub mod pg;
pub mod qdrant;
pub mod rustfs;
