export interface User {
  id: number;
  name: string;
  email: string;
}

export interface UserInput {
  name: string;
  email: string;
}

export class ApiError extends Error {
  constructor(public readonly status: number, message: string) {
    super(message);
    this.name = "ApiError";
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function parseUser(value: unknown): User {
  if (
    !isRecord(value) ||
    typeof value.id !== "number" ||
    !Number.isSafeInteger(value.id) ||
    value.id < 1 ||
    typeof value.name !== "string" ||
    typeof value.email !== "string"
  ) {
    throw new Error("服务器返回了无法识别的用户资料。");
  }
  return { id: value.id, name: value.name, email: value.email };
}

function userPath(id: number): string {
  if (!Number.isSafeInteger(id) || id < 1) throw new Error("用户编号无效。");
  return `/api/users/${id}`;
}

async function request(path: string, method: string, input?: UserInput): Promise<unknown> {
  const options: RequestInit = { method, headers: { Accept: "application/json" } };
  if (input !== undefined) {
    options.headers = { ...options.headers, "Content-Type": "application/json" };
    options.body = JSON.stringify(input);
  }
  let response: Response;
  try {
    response = await fetch(path, options);
  } catch {
    throw new Error("无法连接服务器，请检查网络后重试。");
  }
  const text = await response.text();
  let body: unknown = null;
  if (text) {
    try {
      body = JSON.parse(text);
    } catch {
      if (response.ok) throw new Error("服务器返回了无效的 JSON 数据。");
    }
  }
  if (!response.ok) {
    const message = isRecord(body) && typeof body.error === "string"
      ? body.error
      : `请求失败（HTTP ${response.status}），请稍后重试。`;
    throw new ApiError(response.status, message);
  }
  return body;
}

export async function listUsers(): Promise<User[]> {
  const body = await request("/api/users", "GET");
  if (!Array.isArray(body)) throw new Error("服务器返回了无法识别的用户列表。");
  return body.map(parseUser);
}

export async function createUser(input: UserInput): Promise<User> {
  return parseUser(await request("/api/users", "POST", input));
}

export async function getUser(id: number): Promise<User> {
  return parseUser(await request(userPath(id), "GET"));
}

export async function updateUser(id: number, input: UserInput): Promise<User> {
  return parseUser(await request(userPath(id), "PUT", input));
}

export async function deleteUser(id: number): Promise<void> {
  await request(userPath(id), "DELETE");
}
