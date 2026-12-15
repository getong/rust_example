use futures::future::BoxFuture;
use gpui_kit::http_client::{
  self, AsyncBody, HttpClient, RedirectPolicy, Request, RequestTimeout, Response,
};

pub(crate) struct HttpClientAdapter<Client>(pub Client);

impl<Client: legacy_http_client::HttpClient> HttpClient for HttpClientAdapter<Client> {
  fn user_agent(&self) -> Option<&http_client::http::HeaderValue> {
    self.0.user_agent()
  }

  fn proxy(&self) -> Option<&http_client::Url> {
    self.0.proxy()
  }

  fn send(
    &self,
    request: Request<AsyncBody>,
  ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
    let mut request = request.map(|body| {
      legacy_http_client::AsyncBody(match body.0 {
        http_client::Inner::Empty => legacy_http_client::Inner::Empty,
        http_client::Inner::Bytes(bytes) => legacy_http_client::Inner::Bytes(bytes),
        http_client::Inner::AsyncReader(reader) => legacy_http_client::Inner::AsyncReader(reader),
      })
    });
    if let Some(policy) = request.extensions().get::<RedirectPolicy>() {
      let policy = match policy {
        RedirectPolicy::NoFollow => legacy_http_client::RedirectPolicy::NoFollow,
        RedirectPolicy::FollowLimit(limit) => {
          legacy_http_client::RedirectPolicy::FollowLimit(*limit)
        }
        RedirectPolicy::FollowAll => legacy_http_client::RedirectPolicy::FollowAll,
      };
      request.extensions_mut().insert(policy);
    }
    if let Some(timeout) = request.extensions().get::<RequestTimeout>() {
      let timeout = legacy_http_client::RequestTimeout(timeout.0);
      request.extensions_mut().insert(timeout);
    }
    let response = self.0.send(request);
    Box::pin(async move { Ok(response.await?.map(AsyncBody::from_reader)) })
  }
}

#[cfg(test)]
mod tests {
  use std::time::Duration;

  use futures::{AsyncReadExt as _, executor::block_on};
  use gpui_kit::http_client::HttpRequestExt as _;

  use super::*;

  struct RecordingClient {
    policy: legacy_http_client::RedirectPolicy,
  }

  impl legacy_http_client::HttpClient for RecordingClient {
    fn user_agent(&self) -> Option<&http_client::http::HeaderValue> {
      None
    }

    fn proxy(&self) -> Option<&http_client::Url> {
      None
    }

    fn send(
      &self,
      request: Request<legacy_http_client::AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<Response<legacy_http_client::AsyncBody>>> {
      assert_eq!(request.method(), http_client::Method::POST);
      assert_eq!(request.uri(), "https://example.com/image");
      assert_eq!(request.headers()["x-gallery"], "example");
      assert_eq!(
        request
          .extensions()
          .get::<legacy_http_client::RedirectPolicy>(),
        Some(&self.policy),
      );
      assert_eq!(
        request
          .extensions()
          .get::<legacy_http_client::RequestTimeout>()
          .map(|timeout| timeout.0),
        Some(Duration::from_secs(5)),
      );
      Box::pin(async move {
        let mut body = String::new();
        request.into_body().read_to_string(&mut body).await?;
        assert_eq!(body, "request body");
        Ok(
          Response::builder()
            .status(201)
            .header("content-type", "image/png")
            .body("response body".to_owned().into())?,
        )
      })
    }
  }

  #[test]
  fn preserves_http_data_redirects_and_timeout() {
    for (policy, expected_policy) in [
      (
        RedirectPolicy::NoFollow,
        legacy_http_client::RedirectPolicy::NoFollow,
      ),
      (
        RedirectPolicy::FollowLimit(3),
        legacy_http_client::RedirectPolicy::FollowLimit(3),
      ),
      (
        RedirectPolicy::FollowAll,
        legacy_http_client::RedirectPolicy::FollowAll,
      ),
    ] {
      let client = HttpClientAdapter(RecordingClient {
        policy: expected_policy,
      });
      let request = Request::builder()
        .method(http_client::Method::POST)
        .uri("https://example.com/image")
        .header("x-gallery", "example")
        .follow_redirects(policy)
        .timeout(Duration::from_secs(5))
        .body("request body".to_owned().into())
        .unwrap();
      block_on(async {
        let response = client.send(request).await.unwrap();
        assert_eq!(response.status(), 201);
        assert_eq!(response.headers()["content-type"], "image/png");
        let mut body = String::new();
        response
          .into_body()
          .read_to_string(&mut body)
          .await
          .unwrap();
        assert_eq!(body, "response body");
      });
    }
  }
}
