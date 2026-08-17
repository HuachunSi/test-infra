//! 用于集成测试的 RustFS 容器启动辅助工具。
//!
//! 使用 testcontainers 启动 RustFS 容器。
//! 与 RustFS 社区版不同，RustFS 在单服务器模式下支持 admin API
//!（例如桶使用量统计），使其适用于需要桶级别指标的集成测试。
//!
//! # 端口
//!
//! - 9000 — S3 兼容 API
//! - 9001 — Web 控制台 / admin API / Prometheus 指标
//!
//! # 默认凭据
//!
//! - Access key: `rustfsadmin`
//! - Secret key: `rustfsadmin`

use aws_credential_types::Credentials;
use aws_sdk_s3::Client;
use aws_sdk_s3::config::{BehaviorVersion, Region};
use std::sync::OnceLock;
use testcontainers::core::IntoContainerPort;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage};

// ── 内联自 arag-storage::RustfsStore ───────────────────────────────────

const DEFAULT_REGION: &str = "cn-north-1";

fn build_s3_client(endpoint: &str, access_key: &str, secret_key: &str) -> Client {
    let credentials = Credentials::new(access_key, secret_key, None, None, "rustfs");
    let config = aws_sdk_s3::Config::builder()
        .endpoint_url(endpoint)
        .credentials_provider(credentials)
        .region(Region::new(DEFAULT_REGION.to_owned()))
        .force_path_style(true)
        .behavior_version(BehaviorVersion::latest())
        .build();
    Client::from_conf(config)
}

// ── 共享容器 ────────────────────────────────────────────────────────

/// 共享的 RustFS 容器，带有缓存的连接参数。
#[derive(Debug)]
pub struct RustfsContainer {
    /// S3 兼容 API 端点（例如 `http://localhost:49153`）。
    pub s3_endpoint: String,
    /// Admin / 指标端点（例如 `http://localhost:49154`）。
    pub admin_endpoint: String,
    /// Access key（默认: `rustfsadmin`）。
    pub access_key: String,
    /// Secret key（默认: `rustfsadmin`）。
    pub secret_key: String,
    /// 持有的容器句柄 — 在测试期间保持容器存活。
    _container: ContainerAsync<GenericImage>,
}

impl RustfsContainer {
    /// 启动 RustFS 容器并在返回前验证 S3 API 连通性。
    pub async fn new() -> Self {
        let container = GenericImage::new("rustfs/rustfs", "1.0.0-beta.8")
            .with_exposed_port(9000.tcp())
            .with_exposed_port(9001.tcp())
            .start()
            .await
            .expect("启动 RustFS 容器失败");

        let host = container
            .get_host()
            .await
            .expect("解析 RustFS 容器主机失败");

        let s3_port = container
            .get_host_port_ipv4(9000)
            .await
            .expect("获取 RustFS S3 端口失败");
        let admin_port = container
            .get_host_port_ipv4(9001)
            .await
            .expect("获取 RustFS admin 端口失败");

        let s3_endpoint = format!("http://{host}:{s3_port}");
        let admin_endpoint = format!("http://{host}:{admin_port}");
        let access_key = "rustfsadmin".to_owned();
        let secret_key = "rustfsadmin".to_owned();

        // 在返回容器之前验证 S3 API 可达。
        connect_with_retry(&s3_endpoint, &access_key, &secret_key, 30)
            .await
            .expect("容器启动后 RustFS S3 API 不可达");

        crate::cleanup::register(container.id().to_owned());

        Self {
            s3_endpoint,
            admin_endpoint,
            access_key,
            secret_key,
            _container: container,
        }
    }
}

async fn connect_with_retry(
    endpoint: &str,
    access_key: &str,
    secret_key: &str,
    max_retries: u32,
) -> Result<(), String> {
    let mut last_err = String::new();
    for _ in 0..max_retries {
        let client = build_s3_client(endpoint, access_key, secret_key);
        match client.list_buckets().send().await {
            Ok(_) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
    }
    Err(last_err)
}

// ── 共享容器单例 ──────────────────────────────────────────────

static RUSTFS: OnceLock<RustfsContainer> = OnceLock::new();
static RUSTFS_INIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 返回对共享 [`RustfsContainer`] 的引用，首次调用时自动启动。
///
/// 使用互斥锁确保在高并发测试场景下仅创建一个容器实例。
pub async fn container() -> &'static RustfsContainer {
    if let Some(c) = RUSTFS.get() {
        return c;
    }

    let _guard = RUSTFS_INIT.lock().await;
    // 双重检查：前一个持有锁的任务可能已完成初始化。
    if let Some(c) = RUSTFS.get() {
        return c;
    }

    let c = RustfsContainer::new().await;
    RUSTFS.set(c).expect("RUSTFS 在互斥锁保护下应未被设置");
    RUSTFS.get().expect("RUSTFS 刚刚初始化")
}
