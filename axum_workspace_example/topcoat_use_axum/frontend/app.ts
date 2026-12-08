import { createUser, deleteUser, listUsers, updateUser } from "./api";
import type { User, UserInput } from "./api";
import { mountDirectories } from "./directory";
import { mountEffects } from "./effects";
import { errorMessage } from "./editor";
import { mountReactDemos } from "./react-demo";
import { mountReactWorkspaces } from "./react-router";

type NoticeKind = "success" | "error";

const pendingForms = new WeakSet<HTMLFormElement>();

function userLink(user: User): HTMLAnchorElement {
  const anchor = document.createElement("a");
  anchor.href = `/users/${user.id}`;
  anchor.dataset.topcoatLink = "never";
  anchor.textContent = "查看用户 →";
  return anchor;
}

function notify(message: string, kind: NoticeKind, user?: User): void {
  const region = document.querySelector<HTMLElement>("#toast-region");
  if (!region) return;
  const toast = document.createElement("div");
  toast.className = `toast notice ${kind}`;
  toast.setAttribute("role", kind === "error" ? "alert" : "status");
  const text = document.createElement("span");
  text.textContent = message;
  toast.append(text);
  if (user) toast.append(userLink(user));
  const close = document.createElement("button");
  close.type = "button";
  close.dataset.dismissToast = "";
  close.setAttribute("aria-label", "关闭提示");
  close.textContent = "×";
  toast.append(close);
  region.replaceChildren(toast);
  window.setTimeout(() => toast.remove(), 7000);
}

function formFeedback(form: HTMLFormElement, message: string, kind: NoticeKind, user?: User): void {
  const feedback = form.querySelector<HTMLElement>("[data-form-feedback]");
  if (!feedback) return;
  feedback.className = `notice form-feedback ${kind}`;
  feedback.setAttribute("role", kind === "error" ? "alert" : "status");
  feedback.textContent = message;
  if (user) feedback.append(" ", userLink(user));
  feedback.hidden = false;
  if (kind === "error") feedback.focus();
}

function setPending(form: HTMLFormElement): () => void {
  const controls = Array.from(form.elements).filter(
    (control): control is HTMLInputElement | HTMLButtonElement =>
      control instanceof HTMLInputElement || control instanceof HTMLButtonElement,
  );
  const original = controls.map(control => ({ control, disabled: control.disabled }));
  const submit = form.querySelector<HTMLButtonElement>('button[type="submit"]');
  const label = submit?.textContent ?? "";
  pendingForms.add(form);
  form.setAttribute("aria-busy", "true");
  for (const control of controls) control.disabled = true;
  if (submit) submit.textContent = "处理中…";
  return () => {
    for (const { control, disabled } of original) control.disabled = disabled;
    if (submit) submit.textContent = label;
    form.removeAttribute("aria-busy");
    pendingForms.delete(form);
  };
}

function syncInput(form: HTMLFormElement, name: string, value: string): void {
  const input = form.elements.namedItem(name);
  if (!(input instanceof HTMLInputElement)) return;
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function invalidatePages(): void {
  window.dispatchEvent(new Event("topcoat:invalidate-prefetches"));
}

async function saveForm(form: HTMLFormElement): Promise<void> {
  if (pendingForms.has(form) || !form.reportValidity()) return;
  const data = new FormData(form);
  const input: UserInput = {
    name: String(data.get("name") ?? "").trim(),
    email: String(data.get("email") ?? "").trim(),
  };
  if (!input.name || !input.email) {
    formFeedback(form, "姓名和邮箱不能只包含空白字符。", "error");
    return;
  }
  const id = form.dataset.userId;
  const restore = setPending(form);
  try {
    const user = id === undefined ? await createUser(input) : await updateUser(Number(id), input);
    invalidatePages();
    const message = id === undefined ? `已创建用户 #${user.id}，可以继续添加。` : "用户资料已保存。";
    if (form.isConnected) {
      syncInput(form, "name", id === undefined ? "" : user.name);
      syncInput(form, "email", id === undefined ? "" : user.email);
      formFeedback(form, message, "success", user);
    }
    notify(message, "success", user);
  } catch (error) {
    if (form.isConnected) formFeedback(form, errorMessage(error), "error");
    else notify(errorMessage(error), "error");
  } finally {
    restore();
  }
}

async function deleteForm(form: HTMLFormElement): Promise<void> {
  if (pendingForms.has(form)) return;
  const id = Number(form.dataset.deleteUser);
  const profile = form.closest<HTMLElement>("[data-user-profile]");
  const restore = setPending(form);
  try {
    await deleteUser(id);
    invalidatePages();
    if (profile?.isConnected) {
      const result = document.createElement("section");
      result.className = "panel empty-state";
      const heading = document.createElement("h1");
      heading.textContent = "用户已删除";
      const description = document.createElement("p");
      description.textContent = `用户 #${id} 已从当前工作区移除。`;
      const back = document.createElement("a");
      back.href = "/users";
      back.className = "button primary";
      back.dataset.topcoatLink = "never";
      back.textContent = "返回用户目录";
      result.append(heading, description, back);
      result.tabIndex = -1;
      profile.replaceChildren(result);
      result.focus();
      document.title = "用户已删除 · Atelier";
    }
    notify("用户已删除。", "success");
  } catch (error) {
    if (form.isConnected) formFeedback(form, errorMessage(error), "error");
    else notify(errorMessage(error), "error");
  } finally {
    restore();
  }
}

function csvCell(value: string): string {
  const safe = /^\s*[=+\-@]/u.test(value) || /^[\t\r]/u.test(value) ? `'${value}` : value;
  return `"${safe.replaceAll('"', '""')}"`;
}

async function exportUsers(button: HTMLButtonElement, suppliedUsers?: User[]): Promise<void> {
  if (button.disabled) return;
  const label = button.textContent;
  const search = document.querySelector<HTMLInputElement>("#search")?.value.trim().toLowerCase() ?? "";
  button.disabled = true;
  button.textContent = "导出中…";
  try {
    const users = suppliedUsers ?? (await listUsers()).filter(user =>
      user.name.toLowerCase().includes(search) || user.email.toLowerCase().includes(search),
    );
    const rows = [["ID", "姓名", "邮箱"], ...users.map(user => [String(user.id), user.name, user.email])];
    const csv = `\uFEFF${rows.map(row => row.map(csvCell).join(",")).join("\r\n")}\r\n`;
    const url = URL.createObjectURL(new Blob([csv], { type: "text/csv;charset=utf-8" }));
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = `atelier-users-${new Date().toISOString().slice(0, 10)}.csv`;
    anchor.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    notify(`已导出 ${users.length} 位用户。`, "success");
  } catch (error) {
    notify(errorMessage(error), "error");
  } finally {
    button.disabled = false;
    button.textContent = label;
  }
}

async function copyEmail(button: HTMLButtonElement): Promise<void> {
  if (button.disabled) return;
  button.disabled = true;
  try {
    await navigator.clipboard.writeText(button.dataset.copyEmail ?? "");
    notify("邮箱已复制。", "success");
  } catch {
    notify("浏览器无法自动复制，请直接选中邮箱复制。", "error");
  } finally {
    button.disabled = false;
  }
}

document.addEventListener("submit", event => {
  const form = event.target;
  if (!(form instanceof HTMLFormElement) || event.defaultPrevented) return;
  if (form.matches("[data-user-form]")) {
    event.preventDefault();
    void saveForm(form);
  } else if (form.matches("[data-delete-user]")) {
    event.preventDefault();
    void deleteForm(form);
  }
});

document.addEventListener("click", event => {
  if (!(event.target instanceof Element)) return;
  const button = event.target.closest<HTMLButtonElement>("button");
  if (!button) return;
  if (button.matches("[data-dismiss-toast]")) button.closest(".toast")?.remove();
  else if (button.matches("[data-export-users]")) void exportUsers(button);
  else if (button.matches("[data-copy-email]")) void copyEmail(button);
});

document.addEventListener("keydown", event => {
  if (event.key !== "/" || event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return;
  const target = event.target;
  if (target instanceof HTMLElement && (target.isContentEditable || target.closest("input, textarea, select"))) return;
  const search = document.querySelector<HTMLInputElement>("#interactive-search") ?? document.querySelector<HTMLInputElement>("#search");
  if (search) {
    event.preventDefault();
    search.focus();
  }
});

function enhanceControls(root: ParentNode): void {
  if (root instanceof HTMLElement && root.matches("[data-typescript-control]") && root.hidden) root.hidden = false;
  for (const control of root.querySelectorAll<HTMLElement>("[data-typescript-control]")) {
    if (control.hidden) control.hidden = false;
  }
}

enhanceControls(document);
mountEffects(document);
const directoryFeedback = { notify, invalidate: invalidatePages, exportUsers };
mountDirectories(directoryFeedback);
mountReactDemos();
mountReactWorkspaces();
new MutationObserver(records => {
  for (const record of records) {
    if (record.type === "attributes" && record.target instanceof HTMLElement) {
      if (record.target.matches("[data-typescript-control]") && record.target.hidden) record.target.hidden = false;
      continue;
    }
    for (const node of record.addedNodes) {
      if (node instanceof HTMLElement) {
        enhanceControls(node);
        mountEffects(node);
      }
    }
  }
  mountDirectories(directoryFeedback);
  mountReactDemos();
  mountReactWorkspaces();
}).observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ["hidden"] });
