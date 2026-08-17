//! 用于集成测试的 PostgreSQL 容器包装器。
//!
//! 使用 testcontainers 从本地 `postgres:latest` 镜像启动 PostgreSQL 容器，
//! 运行 `deploy/migrations/` 中的迁移脚本，并填充测试用户。

use anyhow::Result;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use testcontainers::GenericImage;

/// 基于 SeaORM ORM 的 PostgreSQL 关系存储。
#[derive(Debug, Clone)]
pub struct PostgresStore {
    pub(crate) db: DatabaseConnection,
}

impl PostgresStore {
    /// 使用连接 URL 创建新的 PostgreSQL 存储。
    pub async fn new(url: &str) -> Result<Self> {
        let db = Database::connect(url)
            .await
            .map_err(|e| anyhow::Error::msg(format!("PostgreSQL 连接失败: {e}")))?;
        Ok(Self { db })
    }

    /// 使用连接池配置创建。
    pub async fn with_config(
        url: &str,
        max_connections: u32,
        min_connections: u32,
    ) -> Result<Self> {
        let mut opt = ConnectOptions::new(url);
        opt.max_connections(max_connections)
            .min_connections(min_connections)
            .connect_timeout(Duration::from_secs(10))
            .idle_timeout(Duration::from_secs(300));

        let db = Database::connect(opt)
            .await
            .map_err(|e| anyhow::Error::msg(format!("PostgreSQL 连接失败: {e}")))?;
        Ok(Self { db })
    }

    /// 获取底层数据库连接。
    #[must_use]
    pub fn connection(&self) -> &DatabaseConnection {
        &self.db
    }

    /// 执行原始 SQL 用于迁移。
    pub async fn execute_raw(&self, sql: &str) -> Result<()> {
        self.db
            .execute_unprepared(sql)
            .await
            .map_err(|e| anyhow::Error::msg(format!("SQL 执行失败: {e}")))?;
        Ok(())
    }
}

/// 已应用迁移并填充测试用户的 PostgreSQL 容器。
#[derive(Debug)]
#[allow(missing_docs)]
pub struct PostgresContainer {
    pub store: PostgresStore,
    pub url: String,
    _container: testcontainers::ContainerAsync<GenericImage>,
}

impl PostgresContainer {
    /// 启动新的 PostgreSQL 容器，运行迁移，并返回就绪的存储实例。
    pub async fn new() -> Self {
        use testcontainers::ImageExt;
        use testcontainers::core::IntoContainerPort;
        use testcontainers::runners::AsyncRunner;

        let container = GenericImage::new("postgres", "18")
            .with_exposed_port(5432.tcp())
            .with_env_var("POSTGRES_PASSWORD", "postgres")
            .with_env_var("POSTGRES_USER", "postgres")
            .with_env_var("POSTGRES_DB", "postgres")
            .start()
            .await
            .expect("启动 PostgreSQL 容器失败");

        let host = container.get_host().await.unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let url = format!("postgres://postgres:postgres@{host}:{port}/postgres");

        let store = Self::connect_with_retry(&url, 10)
            .await
            .expect("重试后仍无法连接 PostgreSQL");

        Self::run_migrations(&store).await;

        crate::cleanup::register(container.id().to_owned());

        Self {
            store,
            url,
            _container: container,
        }
    }

    async fn connect_with_retry(url: &str, max_retries: u32) -> Option<PostgresStore> {
        for i in 0..max_retries {
            match PostgresStore::with_config(url, 10, 2).await {
                Ok(store) => return Some(store),
                Err(_e) if i < max_retries - 1 => {
                    tokio::time::sleep(std::time::Duration::from_millis(500 * 2u64.pow(i))).await;
                }
                Err(_) => {}
            }
        }
        None
    }

    async fn run_migrations(store: &PostgresStore) {
        let dir = Self::migration_dir();
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .expect("读取迁移目录失败")
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "sql"))
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in &entries {
            let sql = std::fs::read_to_string(entry.path())
                .unwrap_or_else(|e| panic!("读取迁移文件失败 {:?}: {e}", entry.path()));
            store
                .execute_raw(&sql)
                .await
                .unwrap_or_else(|e| panic!("迁移执行失败 {:?}: {e}", entry.file_name()));
        }
    }

    fn migration_dir() -> PathBuf {
        // test-infra 位于 workspace 根的 base-infra/ 下，
        // 相对其 manifest 目录向上两级即 workspace 根的 deploy/migrations。
        let cargo_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let candidate = cargo_dir.join("../../deploy/migrations");
        if candidate.exists() {
            return candidate;
        }
        PathBuf::from("deploy/migrations")
    }
}

// ── 共享容器单例 ──────────────────────────────────────

static TEST_DB: OnceLock<PostgresContainer> = OnceLock::new();
static TEST_DB_INIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 返回对共享 [`PostgresContainer`] 的引用，首次调用时自动启动。
pub async fn container() -> &'static PostgresContainer {
    if let Some(db) = TEST_DB.get() {
        return db;
    }

    // 互斥初始化 —— 防止并发测试同时启动多个容器。
    let _guard = TEST_DB_INIT.lock().await;
    // 双重检查：前一个持有锁的任务可能已完成初始化。
    if let Some(c) = TEST_DB.get() {
        return c;
    }

    let c = PostgresContainer::new().await;

    // 锁保证此处 set 一定成功。
    TEST_DB.set(c).expect("TEST_DB 在互斥锁保护下应未被设置");
    TEST_DB.get().expect("TEST_DB 刚刚初始化")
}

/// 返回一个小连接池（最多 2 个连接）的 [`PostgresStore`]，
/// 避免并行测试耗尽 PostgreSQL 连接。
pub async fn store() -> DatabaseConnection {
    let url = &container().await.url;
    PostgresStore::with_config(url, 2, 1)
        .await
        .expect("连接共享 PG 容器失败")
        .db
}
