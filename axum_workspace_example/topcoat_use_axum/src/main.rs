use std::{collections::BTreeMap, sync::Arc};

use axum::{
  Json, Router as AxumRouter,
  extract::{Path, State},
  http::{Method, StatusCode, header},
  routing::get,
};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use topcoat::{
  asset::{AssetBundle, RouterBuilderAssetExt},
  router::{Router, RouterBuilderDiscoverExt, StripPrefixLayer, tower::TowerRoute},
  runtime::RuntimeLayer,
};

mod frontend;

type AppState = Arc<RwLock<UserStore>>;
type ApiResult<T> = Result<T, (StatusCode, Json<ErrorResponse>)>;

#[derive(Default)]
struct UserStore {
  next_id: u64,
  users: BTreeMap<u64, User>,
}

#[derive(Clone, Deserialize, Serialize)]
struct User {
  id: u64,
  name: String,
  email: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct UserInput {
  name: String,
  email: String,
}

#[derive(Serialize)]
struct ErrorResponse {
  error: &'static str,
}

impl UserInput {
  fn validate(self) -> ApiResult<Self> {
    let name = self.name.trim().to_owned();
    let email = self.email.trim().to_owned();
    if name.is_empty() || email.is_empty() {
      return Err((
        StatusCode::BAD_REQUEST,
        Json(ErrorResponse {
          error: "name and email must not be empty",
        }),
      ));
    }
    Ok(Self { name, email })
  }
}

fn user_not_found() -> (StatusCode, Json<ErrorResponse>) {
  (
    StatusCode::NOT_FOUND,
    Json(ErrorResponse {
      error: "user not found",
    }),
  )
}

async fn list_users(State(state): State<AppState>) -> Json<Vec<User>> {
  let store = state.read().await;
  Json(store.users.values().cloned().collect())
}

async fn get_user(State(state): State<AppState>, Path(id): Path<u64>) -> ApiResult<Json<User>> {
  let store = state.read().await;
  store
    .users
    .get(&id)
    .cloned()
    .map(Json)
    .ok_or_else(user_not_found)
}

async fn create_user(
  State(state): State<AppState>,
  Json(input): Json<UserInput>,
) -> ApiResult<(StatusCode, [(header::HeaderName, String); 1], Json<User>)> {
  let input = input.validate()?;
  let mut store = state.write().await;
  store.next_id += 1;
  let user = User {
    id: store.next_id,
    name: input.name,
    email: input.email,
  };
  store.users.insert(user.id, user.clone());
  Ok((
    StatusCode::CREATED,
    [(header::LOCATION, format!("/api/users/{}", user.id))],
    Json(user),
  ))
}

async fn update_user(
  State(state): State<AppState>,
  Path(id): Path<u64>,
  Json(input): Json<UserInput>,
) -> ApiResult<Json<User>> {
  let input = input.validate()?;
  let mut store = state.write().await;
  let user = store.users.get_mut(&id).ok_or_else(user_not_found)?;
  user.name = input.name;
  user.email = input.email;
  Ok(Json(user.clone()))
}

async fn delete_user(State(state): State<AppState>, Path(id): Path<u64>) -> ApiResult<StatusCode> {
  let mut store = state.write().await;
  store.users.remove(&id).ok_or_else(user_not_found)?;
  Ok(StatusCode::NO_CONTENT)
}

fn api_router() -> AxumRouter {
  AxumRouter::new()
    .route("/users", get(list_users).post(create_user))
    .route(
      "/users/{id}",
      get(get_user).put(update_user).delete(delete_user),
    )
    .with_state(AppState::default())
}

fn app_router(assets: AssetBundle) -> Router {
  let api = api_router();
  Router::builder()
    .discover()
    .with(frontend::ApiClient(api.clone()))
    .assets(assets)
    .route(TowerRoute::new(Method::GET, "/api/users", api.clone()))
    .route(TowerRoute::new(Method::POST, "/api/users", api.clone()))
    .route(TowerRoute::new(Method::GET, "/api/users/{id}", api.clone()))
    .route(TowerRoute::new(Method::PUT, "/api/users/{id}", api.clone()))
    .route(TowerRoute::new(Method::DELETE, "/api/users/{id}", api))
    .layer(StripPrefixLayer::new("/api"))
    .layer(RuntimeLayer::new())
    .build()
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
  println!("listen to http://127.0.0.1:3000");
  let assets = tokio::task::spawn_blocking(frontend::load_assets)
    .await
    .map_err(std::io::Error::other)??;
  topcoat::start(app_router(assets)).await
}
