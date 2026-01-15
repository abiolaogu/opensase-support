//! OpenSASE Support - Self-hosted Support Ticket System

use anyhow::Result;
use axum::{extract::{Path, Query, State}, http::StatusCode, routing::{get, post, put}, Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgPoolOptions;
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Ticket {
    pub id: Uuid, pub ticket_number: String, pub subject: String, pub description: String,
    pub customer_email: String, pub customer_name: Option<String>,
    pub priority: String, pub status: String, pub category: Option<String>,
    pub assignee_id: Option<Uuid>, pub created_at: DateTime<Utc>, pub updated_at: DateTime<Utc>, pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TicketComment { pub id: Uuid, pub ticket_id: Uuid, pub author_type: String, pub author_id: Option<Uuid>, pub author_email: String, pub content: String, pub is_internal: bool, pub created_at: DateTime<Utc> }

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct KbArticle { pub id: Uuid, pub title: String, pub slug: String, pub content: String, pub category_id: Option<Uuid>, pub status: String, pub view_count: i32, pub created_at: DateTime<Utc>, pub updated_at: DateTime<Utc> }

#[derive(Clone)] pub struct AppState { pub db: sqlx::PgPool }

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::registry().with(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).with(tracing_subscriber::fmt::layer()).init();
    let db = PgPoolOptions::new().max_connections(10).connect(&std::env::var("DATABASE_URL")?).await?;
    sqlx::migrate!("./migrations").run(&db).await?;
    let state = AppState { db };

    let app = Router::new()
        .route("/health", get(|| async { Json(serde_json::json!({"status": "healthy", "service": "opensase-support"})) }))
        .route("/api/v1/tickets", get(list_tickets).post(create_ticket))
        .route("/api/v1/tickets/:id", get(get_ticket).put(update_ticket))
        .route("/api/v1/tickets/:id/comments", get(list_comments).post(add_comment))
        .route("/api/v1/tickets/:id/close", post(close_ticket))
        .route("/api/v1/kb/articles", get(list_articles).post(create_article))
        .route("/api/v1/kb/articles/:id", get(get_article))
        .layer(TraceLayer::new_for_http()).layer(CorsLayer::permissive()).with_state(state);

    let port = std::env::var("PORT").unwrap_or_else(|_| "8085".to_string());
    tracing::info!("🚀 OpenSASE Support listening on 0.0.0.0:{}", port);
    axum::serve(tokio::net::TcpListener::bind(format!("0.0.0.0:{}", port)).await?, app).await?;
    Ok(())
}

#[derive(Debug, Deserialize)] pub struct ListParams { pub page: Option<u32>, pub per_page: Option<u32>, pub status: Option<String> }
#[derive(Debug, Serialize)] pub struct PaginatedResponse<T> { pub data: Vec<T>, pub total: i64, pub page: u32 }

async fn list_tickets(State(s): State<AppState>, Query(p): Query<ListParams>) -> Result<Json<PaginatedResponse<Ticket>>, (StatusCode, String)> {
    let page = p.page.unwrap_or(1).max(1); let per_page = p.per_page.unwrap_or(20).min(100);
    let tickets = sqlx::query_as::<_, Ticket>("SELECT * FROM tickets ORDER BY created_at DESC LIMIT $1 OFFSET $2")
        .bind(per_page as i64).bind(((page-1)*per_page) as i64).fetch_all(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let total: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tickets").fetch_one(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(PaginatedResponse { data: tickets, total: total.0, page }))
}

async fn get_ticket(State(s): State<AppState>, Path(id): Path<Uuid>) -> Result<Json<Ticket>, (StatusCode, String)> {
    sqlx::query_as::<_, Ticket>("SELECT * FROM tickets WHERE id = $1").bind(id).fetch_optional(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?.map(Json).ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))
}

#[derive(Debug, Deserialize)] pub struct CreateTicketRequest { pub subject: String, pub description: String, pub customer_email: String, pub customer_name: Option<String>, pub priority: Option<String>, pub category: Option<String> }

async fn create_ticket(State(s): State<AppState>, Json(r): Json<CreateTicketRequest>) -> Result<(StatusCode, Json<Ticket>), (StatusCode, String)> {
    let ticket_num = format!("TKT-{:06}", rand::random::<u32>() % 1000000);
    let ticket = sqlx::query_as::<_, Ticket>("INSERT INTO tickets (id, ticket_number, subject, description, customer_email, customer_name, priority, status, category, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7, 'open', $8, NOW(), NOW()) RETURNING *")
        .bind(Uuid::now_v7()).bind(&ticket_num).bind(&r.subject).bind(&r.description).bind(&r.customer_email).bind(&r.customer_name).bind(r.priority.as_deref().unwrap_or("medium")).bind(&r.category)
        .fetch_one(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok((StatusCode::CREATED, Json(ticket)))
}

async fn update_ticket(State(s): State<AppState>, Path(id): Path<Uuid>, Json(r): Json<serde_json::Value>) -> Result<Json<Ticket>, (StatusCode, String)> {
    let status = r.get("status").and_then(|v| v.as_str()).unwrap_or("open");
    let ticket = sqlx::query_as::<_, Ticket>("UPDATE tickets SET status = $2, updated_at = NOW() WHERE id = $1 RETURNING *")
        .bind(id).bind(status).fetch_optional(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?.ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
    Ok(Json(ticket))
}

async fn close_ticket(State(s): State<AppState>, Path(id): Path<Uuid>) -> Result<Json<Ticket>, (StatusCode, String)> {
    let ticket = sqlx::query_as::<_, Ticket>("UPDATE tickets SET status = 'closed', resolved_at = NOW(), updated_at = NOW() WHERE id = $1 RETURNING *")
        .bind(id).fetch_optional(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?.ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
    Ok(Json(ticket))
}

async fn list_comments(State(s): State<AppState>, Path(id): Path<Uuid>) -> Result<Json<Vec<TicketComment>>, (StatusCode, String)> {
    let comments = sqlx::query_as::<_, TicketComment>("SELECT * FROM ticket_comments WHERE ticket_id = $1 ORDER BY created_at").bind(id).fetch_all(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(comments))
}

#[derive(Debug, Deserialize)] pub struct AddCommentRequest { pub content: String, pub author_email: String, pub is_internal: Option<bool> }

async fn add_comment(State(s): State<AppState>, Path(id): Path<Uuid>, Json(r): Json<AddCommentRequest>) -> Result<(StatusCode, Json<TicketComment>), (StatusCode, String)> {
    let comment = sqlx::query_as::<_, TicketComment>("INSERT INTO ticket_comments (id, ticket_id, author_type, author_email, content, is_internal, created_at) VALUES ($1, $2, 'customer', $3, $4, $5, NOW()) RETURNING *")
        .bind(Uuid::now_v7()).bind(id).bind(&r.author_email).bind(&r.content).bind(r.is_internal.unwrap_or(false))
        .fetch_one(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok((StatusCode::CREATED, Json(comment)))
}

async fn list_articles(State(s): State<AppState>) -> Result<Json<Vec<KbArticle>>, (StatusCode, String)> {
    let articles = sqlx::query_as::<_, KbArticle>("SELECT * FROM kb_articles WHERE status = 'published' ORDER BY created_at DESC").fetch_all(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(articles))
}

async fn get_article(State(s): State<AppState>, Path(id): Path<Uuid>) -> Result<Json<KbArticle>, (StatusCode, String)> {
    sqlx::query("UPDATE kb_articles SET view_count = view_count + 1 WHERE id = $1").bind(id).execute(&s.db).await.ok();
    sqlx::query_as::<_, KbArticle>("SELECT * FROM kb_articles WHERE id = $1").bind(id).fetch_optional(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?.map(Json).ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))
}

#[derive(Debug, Deserialize)] pub struct CreateArticleRequest { pub title: String, pub content: String, pub category_id: Option<Uuid> }

async fn create_article(State(s): State<AppState>, Json(r): Json<CreateArticleRequest>) -> Result<(StatusCode, Json<KbArticle>), (StatusCode, String)> {
    let slug = r.title.to_lowercase().replace(' ', "-");
    let article = sqlx::query_as::<_, KbArticle>("INSERT INTO kb_articles (id, title, slug, content, category_id, status, view_count, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, 'published', 0, NOW(), NOW()) RETURNING *")
        .bind(Uuid::now_v7()).bind(&r.title).bind(&slug).bind(&r.content).bind(r.category_id)
        .fetch_one(&s.db).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok((StatusCode::CREATED, Json(article)))
}
