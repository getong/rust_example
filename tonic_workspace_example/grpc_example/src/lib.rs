use std::sync::Mutex;

use grpc::{GrpcStatus, ServerRequestSingle, ServerResponseUnarySink};
use protobuf::RepeatedField;
use todo::{CreateTodoRequest, CreateTodoResponse, GetTodosRequest, GetTodosResponse, TodoItem};
use todo_grpc::Todo;

#[allow(renamed_and_removed_lints, unused_parens, mismatched_lifetime_syntaxes)]
pub mod generated {
  include!(concat!(env!("OUT_DIR"), "/mod.rs"));
}

pub use generated::{todo, todo_grpc};

#[derive(Debug, Default)]
pub struct TodoService {
  todos: Mutex<Vec<TodoItem>>,
}

impl Todo for TodoService {
  fn get_todos(
    &self,
    _context: grpc::ServerHandlerContext,
    _request: ServerRequestSingle<GetTodosRequest>,
    response: ServerResponseUnarySink<GetTodosResponse>,
  ) -> grpc::Result<()> {
    let todos = match self.todos.lock() {
      Ok(todos) => todos.clone(),
      Err(_) => {
        return response
          .send_grpc_error(GrpcStatus::Internal, "todo storage unavailable".to_owned());
      }
    };

    let mut result = GetTodosResponse::new();
    result.set_todos(RepeatedField::from_vec(todos));
    response.finish(result)
  }

  fn create_todo(
    &self,
    _context: grpc::ServerHandlerContext,
    request: ServerRequestSingle<CreateTodoRequest>,
    response: ServerResponseUnarySink<CreateTodoResponse>,
  ) -> grpc::Result<()> {
    let mut payload = request.message;
    let name = payload.get_name().trim();

    if name.is_empty() {
      return reject_todo(response, "todo name must not be empty");
    }

    if !(1 ..= 5).contains(&payload.get_priority()) {
      return reject_todo(response, "priority must be between 1 and 5");
    }

    let mut todo = TodoItem::new();
    todo.set_name(name.to_owned());
    todo.set_description(payload.take_description());
    todo.set_priority(payload.get_priority());
    todo.set_completed(false);

    match self.todos.lock() {
      Ok(mut todos) => todos.push(todo.clone()),
      Err(_) => {
        return response
          .send_grpc_error(GrpcStatus::Internal, "todo storage unavailable".to_owned());
      }
    }

    let mut result = CreateTodoResponse::new();
    result.set_todo(todo);
    result.set_status(true);
    response.finish(result)
  }
}

fn reject_todo(
  response: ServerResponseUnarySink<CreateTodoResponse>,
  message: &str,
) -> grpc::Result<()> {
  let mut result = CreateTodoResponse::new();
  result.set_status(false);
  result.set_error(message.to_owned());
  response.finish(result)
}
