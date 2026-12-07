import { createUser, updateUser } from "./api";
import type { User } from "./api";

export interface Feedback {
  notify(message: string, kind: "success" | "error", user?: User): void;
  invalidate(): void;
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "操作未完成，请稍后重试。";
}

export function openEditor(user: User | undefined, saved: (user: User) => void, feedback: Feedback, signal: AbortSignal): void {
  const previousFocus = document.activeElement;
  const directory = previousFocus instanceof HTMLElement ? previousFocus.closest<HTMLElement>("[data-directory-app]") : null;
  const dialog = document.createElement("dialog");
  dialog.className = "user-dialog";
  dialog.setAttribute("aria-labelledby", "quick-editor-title");
  dialog.innerHTML = `
    <form novalidate class="quick-editor">
      <div class="dialog-heading"><div><p class="eyebrow">QUICK EDITOR</p><h2 id="quick-editor-title"></h2></div>
        <button type="button" class="dialog-close" data-cancel aria-label="关闭编辑弹窗">×</button></div>
      <div class="quick-preview"><span class="avatar" data-preview-avatar>＋</span>
        <div><strong data-preview-name>等待输入姓名</strong><p data-preview-email>等待输入邮箱</p></div><span class="preview-badge">实时预览</span></div>
      <label for="quick-name">用户姓名</label>
      <input id="quick-name" name="name" required autocomplete="name" aria-describedby="quick-name-error" placeholder="例如：林小夏">
      <p class="field-error" id="quick-name-error"></p>
      <label for="quick-email">电子邮箱</label>
      <input id="quick-email" name="email" type="email" required autocomplete="email" aria-describedby="quick-email-error" placeholder="name@example.com">
      <p class="field-error" id="quick-email-error"></p>
      <div class="validation-progress"><progress max="2" value="0" aria-label="资料完整度"></progress><span data-progress></span></div>
      <p class="notice error" data-error role="alert" hidden></p>
      <div class="dialog-actions"><button type="button" class="button secondary" data-cancel>取消</button>
        <button type="submit" class="button primary">保存用户</button></div>
    </form>`;
  const form = dialog.querySelector<HTMLFormElement>("form")!;
  const name = dialog.querySelector<HTMLInputElement>("#quick-name")!;
  const email = dialog.querySelector<HTMLInputElement>("#quick-email")!;
  const submit = dialog.querySelector<HTMLButtonElement>('button[type="submit"]')!;
  const error = dialog.querySelector<HTMLElement>("[data-error]")!;
  const touched = new Set<string>();
  let pending = false;
  name.value = user?.name ?? "";
  email.value = user?.email ?? "";
  dialog.querySelector<HTMLElement>("h2")!.textContent = user ? `编辑用户 #${user.id}` : "添加一位新伙伴";

  function validate(): boolean {
    const nameError = name.value.trim() ? "" : "请输入姓名，不能只包含空白。";
    const emailError = !email.value.trim() ? "请输入邮箱。" : email.validity.typeMismatch ? "请输入有效的邮箱地址。" : "";
    for (const [input, message] of [[name, nameError], [email, emailError]] as const) {
      const showError = touched.has(input.name) && Boolean(message);
      input.setAttribute("aria-invalid", String(showError));
      dialog.querySelector<HTMLElement>(`#quick-${input.name}-error`)!.textContent = showError ? message : "";
    }
    const complete = Number(!nameError) + Number(!emailError);
    dialog.querySelector<HTMLProgressElement>("progress")!.value = complete;
    dialog.querySelector<HTMLElement>("[data-progress]")!.textContent = `${complete} / 2 项已完成`;
    dialog.querySelector<HTMLElement>("[data-preview-name]")!.textContent = name.value.trim() || "等待输入姓名";
    dialog.querySelector<HTMLElement>("[data-preview-email]")!.textContent = email.value.trim() || "等待输入邮箱";
    dialog.querySelector<HTMLElement>("[data-preview-avatar]")!.textContent = Array.from(name.value.trim())[0] ?? "＋";
    submit.disabled = pending || complete !== 2;
    return complete === 2;
  }

  const closeOnAbort = (): void => { dialog.close(); dialog.remove(); };
  dialog.addEventListener("close", () => {
    signal.removeEventListener("abort", closeOnAbort);
    dialog.remove();
    if (previousFocus instanceof HTMLElement && previousFocus.isConnected) previousFocus.focus();
    else directory?.querySelector<HTMLInputElement>("#interactive-search")?.focus();
  }, { once: true });
  signal.addEventListener("abort", closeOnAbort, { once: true });
  dialog.addEventListener("cancel", event => { if (pending) event.preventDefault(); });
  dialog.addEventListener("click", event => {
    if (!pending && event.target instanceof Element && event.target.closest("[data-cancel]")) dialog.close();
  });
  form.addEventListener("input", event => {
    if (event.target instanceof HTMLInputElement) touched.add(event.target.name);
    error.hidden = true;
    validate();
  });
  form.addEventListener("submit", event => {
    event.preventDefault();
    touched.add("name");
    touched.add("email");
    if (pending || !validate()) return;
    const input = { name: name.value.trim(), email: email.value.trim() };
    pending = true;
    form.setAttribute("aria-busy", "true");
    for (const control of form.querySelectorAll<HTMLInputElement | HTMLButtonElement>("input, button")) control.disabled = true;
    submit.textContent = "保存中…";
    void (async () => {
      try {
        const result = user ? await updateUser(user.id, input) : await createUser(input);
        feedback.invalidate();
        if (!signal.aborted) saved(result);
        feedback.notify(user ? "资料已更新，目录已同步。" : "用户已添加到目录。", "success", result);
        dialog.close();
      } catch (reason) {
        if (signal.aborted) feedback.notify(errorMessage(reason), "error");
        else { error.textContent = errorMessage(reason); error.hidden = false; }
      } finally {
        pending = false;
        form.removeAttribute("aria-busy");
        for (const control of form.querySelectorAll<HTMLInputElement | HTMLButtonElement>("input, button")) control.disabled = false;
        submit.textContent = "保存用户";
        validate();
      }
    })();
  });
  validate();
  document.body.append(dialog);
  dialog.showModal();
  name.focus();
}

export function confirmDeletion(count: number, signal: AbortSignal): Promise<boolean> {
  return new Promise(resolve => {
    const previousFocus = document.activeElement;
    const dialog = document.createElement("dialog");
    dialog.className = "user-dialog confirmation-dialog";
    dialog.setAttribute("aria-labelledby", "bulk-delete-title");
    dialog.innerHTML = `<form method="dialog"><p class="eyebrow">DELETE USERS</p><h2 id="bulk-delete-title"></h2>
      <p>删除后无法恢复。取消将保留当前选择。</p><div class="dialog-actions">
      <button class="button secondary" value="cancel" autofocus>保留用户</button>
      <button class="button danger" value="delete">确认批量删除</button></div></form>`;
    dialog.querySelector<HTMLElement>("h2")!.textContent = `删除选中的 ${count} 位用户？`;
    const abort = (): void => { dialog.close("cancel"); dialog.remove(); };
    signal.addEventListener("abort", abort, { once: true });
    dialog.addEventListener("close", () => {
      signal.removeEventListener("abort", abort);
      const confirmed = dialog.returnValue === "delete";
      dialog.remove();
      if (previousFocus instanceof HTMLElement && previousFocus.isConnected) previousFocus.focus();
      resolve(confirmed);
    }, { once: true });
    document.body.append(dialog);
    dialog.showModal();
  });
}
