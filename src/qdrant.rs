//! 用于集成测试的 Qdrant 容器启动辅助工具。
//!
//! 使用 testcontainers 启动 Qdrant 容器，配置与 docker-compose.yml 一致。
//! 容器缓存在 [`OnceLock`] 中，所有测试共享同一个实例。

use std::sync::OnceLock;
use std::time::Duration;
use testcontainers::core::IntoContainerPort;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

/// 共享的 Qdrant 容器，带有缓存的 gRPC URL，底层 Docker 容器在 drop 时停止。
pub struct QdrantContainer {
    /// gRPC 端点 URL（例如 `http://localhost:49153`）。
    pub grpc_url: String,
    /// REST API 端点 URL（例如 `http://localhost:49154`）。
    pub rest_url: String,
    _container: ContainerAsync<GenericImage>,
}

// 手动实现 Debug — ContainerAsync 未实现 Debug。
impl std::fmt::Debug for QdrantContainer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QdrantContainer")
            .field("grpc_url", &self.grpc_url)
            .finish_non_exhaustive()
    }
}

impl QdrantContainer {
    /// 启动 Qdrant 容器并在返回前验证连通性。
    pub async fn new() -> Result<Self, String> {
        let container = GenericImage::new("qdrant/qdrant", "v1.18")
            .with_exposed_port(6334.tcp())
            .with_exposed_port(6333.tcp())
            .with_env_var("QDRANT__SERVICE__GRPC_PORT", "6334")
            .with_shm_size(256 * 1024 * 1024) // 256 MiB — Docker Desktop Mac 默认 64 MiB 太小
            .start()
            .await
            .expect("启动 Qdrant 容器失败");

        let host = container
            .get_host()
            .await
            .expect("解析 Qdrant 容器主机失败");
        let grpc_port = container
            .get_host_port_ipv4(6334)
            .await
            .expect("获取 Qdrant gRPC 端口失败");
        let rest_port = container
            .get_host_port_ipv4(6333)
            .await
            .expect("获取 Qdrant REST 端口失败");

        let grpc_url = format!("http://{host}:{grpc_port}");
        let rest_url = format!("http://{host}:{rest_port}");

        // 在验证之前注册 atexit 清理（以防验证时 panic）。
        crate::cleanup::register(container.id().to_owned());

        // 给 Qdrant 一些初始化时间，然后通过 Qdrant 客户端验证 gRPC 连通性
        // （HTTP/2 gRPC，比 macOS Docker Desktop 上的原始 TCP 探测更可靠）。
        tokio::time::sleep(Duration::from_secs(3)).await;
        verify_qdrant_ready(&grpc_url).await?;

        Ok(Self {
            grpc_url,
            rest_url,
            _container: container,
        })
    }
}

/// 通过调用 Qdrant 的 gRPC health/collections API 验证其是否可达。
///
/// 使用实际的 Qdrant 客户端（与测试代码路径相同），而非原始 TCP 探测。
/// 后者在 macOS Docker Desktop 上不可靠，因为通过 Linux VM 的端口转发
/// 可能在容器完全初始化之前不接受裸 TCP 连接。
async fn verify_qdrant_ready(grpc_url: &str) -> Result<(), String> {
    // 使用 qdrant-client 执行真正的 gRPC 调用 — 经过完整的 HTTP/2 协议栈，
    // 比原始 TCP 更可靠。
    let mut config = qdrant_client::Qdrant::from_url(grpc_url);
    config.set_pool_size(1);
    let client = config
        .skip_compatibility_check()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("构建 qdrant 客户端失败: {e}"))?;

    for attempt in 0..30 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        match client.list_collections().await {
            Ok(_) => return Ok(()),
            Err(e) => {
                if attempt == 29 {
                    return Err(format!("Qdrant 在 30 次尝试后仍未就绪: {e}"));
                }
            }
        }
    }
    unreachable!()
}

// ── 共享容器单例 ──────────────────────────────────────

static QDRANT: OnceLock<QdrantContainer> = OnceLock::new();
static QDRANT_INIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 返回对共享 [`QdrantContainer`] 的引用，首次调用时自动启动。
///
/// 使用互斥锁确保在高并发测试场景下仅创建一个容器实例，
/// 避免 [`OnceLock`] 的 check-then-set 竞态条件导致重复创建容器。
///
/// # Panics
///
/// 如果 Docker Qdrant 容器无法启动则 panic。
/// 使用 [`try_container`] 获取不 panic 的版本。
pub async fn container() -> &'static QdrantContainer {
    if let Some(c) = QDRANT.get() {
        return c;
    }

    // 互斥初始化 —— 防止并发测试同时启动多个容器。
    let _guard = QDRANT_INIT.lock().await;
    // 双重检查：前一个持有锁的任务可能已完成初始化。
    if let Some(c) = QDRANT.get() {
        return c;
    }

    let c = QdrantContainer::new().await.expect("启动 Qdrant 容器失败");
    // 锁保证此处 set 一定成功。
    QDRANT.set(c).expect("QDRANT 在互斥锁保护下应未被设置");
    QDRANT.get().expect("QDRANT 刚刚初始化")
}

/// [`container`] 的不 panic 版本。
///
/// 当 Docker Qdrant 容器无法启动时返回 `None`，而不是 panic。
pub async fn try_container() -> Option<&'static QdrantContainer> {
    if let Some(c) = QDRANT.get() {
        return Some(c);
    }

    let _guard = QDRANT_INIT.lock().await;
    if let Some(c) = QDRANT.get() {
        return Some(c);
    }

    match QdrantContainer::new().await {
        Ok(c) => {
            QDRANT.set(c).expect("QDRANT 在互斥锁保护下应未被设置");
            QDRANT.get()
        }
        Err(e) => {
            eprintln!("Qdrant 容器不可用: {e}");
            None
        }
    }
}
