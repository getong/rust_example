import { ApiError, createUser, deleteUser, listUsers } from "./api";
import type { User, UserInput } from "./api";
import { confirmDeletion, errorMessage, openEditor } from "./editor";
import type { Feedback } from "./editor";

interface DirectoryFeedback extends Feedback {
  exportUsers(button: HTMLButtonElement, users: User[]): Promise<void>;
}

type ViewMode = "cards" | "table";
type SortOrder = "newest" | "oldest" | "name" | "email";

const mounted = new Map<HTMLElement, Directory>();
const demoUsers: UserInput[] = [
  { name: "林小夏", email: "xiaxia@atelier.design" },
  { name: "陈一舟", email: "yizhou@studio.dev" },
  { name: "周晚晴", email: "wanqing@atelier.design" },
  { name: "Alex Morgan", email: "alex@studio.dev" },
  { name: "苏可", email: "suke@example.com" },
  { name: "Jamie Chen", email: "jamie@atelier.design" },
  { name: "许星野", email: "xingye@example.com" },
  { name: "吴青", email: "wuqing@studio.dev" },
];

function element<Tag extends keyof HTMLElementTagNameMap>(tag: Tag, className: string, text?: string): HTMLElementTagNameMap[Tag] {
  const node = document.createElement(tag);
  node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function button(action: string, label: string, className = "button secondary"): HTMLButtonElement {
  const node = element("button", className, label);
  node.type = "button";
  node.dataset.action = action;
  return node;
}

function domainOf(user: User): string {
  return user.email.split("@").at(-1)?.trim().toLowerCase() || "未分类";
}

function readPreference(key: string): string | null {
  try { return localStorage.getItem(key); } catch { return null; }
}

function savePreference(key: string, value: string): void {
  try { localStorage.setItem(key, value); } catch { return; }
}

class Directory {
  private readonly controller = new AbortController();
  private users: User[] = [];
  private selected = new Set<number>();
  private query: string;
  private domain = "";
  private view: ViewMode = readPreference("atelier.view") === "table" ? "table" : "cards";
  private sort: SortOrder = "newest";
  private page = 1;
  private pageSize = Number(readPreference("atelier.pageSize")) === 12 ? 12 : 6;
  private busy = false;
  private loaded = false;
  private statusText = "正在同步用户目录…";
  private statusError = false;

  constructor(readonly root: HTMLElement, private readonly feedback: DirectoryFeedback) {
    this.query = root.closest<HTMLElement>("[data-directory-workspace]")?.dataset.initialQuery ?? "";
    root.innerHTML = `
      <div data-workbench>
        <div class="workbench-intro"><div><p class="eyebrow">PEOPLE / INTERACTIVE WORKSPACE</p><h2>让用户管理，轻快一点。</h2>
          <p>切换视图、快速编辑、批量整理，所有变化即刻呈现。</p></div><span class="live-badge"><i></i>交互已启用</span></div>
        <div class="workspace-metrics" aria-live="polite">
          <div><span>工作区用户</span><strong data-total>0</strong></div>
          <div><span>当前匹配</span><strong data-matched>0</strong></div>
          <div><span>已选择</span><strong data-selected-count>0</strong></div>
        </div>
        <div class="workbench-toolbar">
          <form role="search" class="search-form" data-local-search><label class="sr-only" for="interactive-search">搜索用户</label>
            <input id="interactive-search" type="search" maxlength="120" placeholder="输入姓名或邮箱，即时筛选…"><kbd>/</kbd></form>
          <div class="view-switch" role="group" aria-label="目录视图">
            <button type="button" data-action="cards" aria-pressed="true">▦ 卡片</button>
            <button type="button" data-action="table" aria-pressed="false">☷ 列表</button></div>
          <button type="button" class="button secondary" data-action="refresh">↻ 刷新</button>
          <button type="button" class="button primary" data-action="create">＋ 快速添加</button>
        </div>
        <div class="directory-filters"><div class="domain-filters" role="group" aria-label="按邮箱域名筛选"></div>
          <label>排序 <select data-sort><option value="newest">最新加入</option><option value="oldest">最早加入</option>
            <option value="name">姓名 A–Z</option><option value="email">邮箱 A–Z</option></select></label></div>
        <div class="selection-toolbar"><label><input type="checkbox" data-select-page> 选择本页</label><span data-selection-label>尚未选择用户</span>
          <div><button type="button" class="text-button" data-action="clear">清空选择</button>
          <button type="button" class="button secondary" data-action="export">导出结果</button>
          <button type="button" class="button danger" data-action="delete">删除所选</button></div></div>
        <p class="directory-status" role="status" data-status></p>
        <div data-results></div>
        <div class="directory-pagination"><label>每页 <select data-page-size><option value="6">6</option><option value="12">12</option></select> 位</label>
          <span data-page-label></span><div><button type="button" class="button secondary" data-action="previous" aria-label="上一页">←</button>
          <button type="button" class="button secondary" data-action="next" aria-label="下一页">→</button></div></div>
      </div>`;
    this.find<HTMLInputElement>("#interactive-search").value = this.query;
    this.find<HTMLSelectElement>("[data-page-size]").value = String(this.pageSize);
    root.addEventListener("click", event => this.click(event), { signal: this.controller.signal });
    root.addEventListener("input", event => {
      if (!(event.target instanceof HTMLInputElement) || event.target.id !== "interactive-search") return;
      this.query = event.target.value;
      this.page = 1;
      this.render();
    }, { signal: this.controller.signal });
    root.addEventListener("change", event => this.change(event), { signal: this.controller.signal });
    root.addEventListener("submit", event => {
      if (event.target instanceof HTMLFormElement && event.target.matches("[data-local-search]")) event.preventDefault();
    }, { signal: this.controller.signal });
    void this.refresh();
  }

  private find<NodeType extends Element = HTMLElement>(selector: string): NodeType {
    return this.root.querySelector<NodeType>(selector)!;
  }

  dispose(): void {
    this.controller.abort();
  }

  syncVisibility(): void {
    if (this.root.hidden) this.root.hidden = false;
    const fallback = this.root.parentElement?.querySelector<HTMLElement>("[data-directory-fallback]");
    if (fallback && fallback.hidden !== this.loaded) fallback.hidden = this.loaded;
  }

  private filtered(): User[] {
    const query = this.query.trim().toLowerCase();
    return this.users.filter(user =>
      (!this.domain || domainOf(user) === this.domain) &&
      (user.name.toLowerCase().includes(query) || user.email.toLowerCase().includes(query)),
    ).sort((first, second) => {
      if (this.sort === "name" || this.sort === "email") {
        return first[this.sort].localeCompare(second[this.sort], "zh-CN", { numeric: true }) || first.id - second.id;
      }
      return this.sort === "newest" ? second.id - first.id : first.id - second.id;
    });
  }

  private setStatus(text: string, error = false): void {
    this.statusText = text;
    this.statusError = error;
  }

  private setMetric(selector: string, value: number): void {
    const node = this.find<HTMLElement>(selector);
    const current = Number(node.textContent?.trim() ?? "0");
    if (node.dataset.rendered !== "true") {
      node.textContent = "0";
      node.dataset.rendered = "true";
      this.animateMetric(node, value);
      return;
    }
    if (current !== value) this.animateMetric(node, value);
  }

  private animateMetric(node: HTMLElement, target: number): void {
    const from = Number(node.textContent?.trim() ?? "0");
    const start = performance.now();
    const duration = 520;
    const step = (now: number) => {
      const progress = Math.min((now - start) / duration, 1);
      const eased = 1 - Math.pow(1 - progress, 3);
      node.textContent = String(Math.round(from + (target - from) * eased));
      if (progress < 1) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }

  private render(): void {
    if (!this.root.isConnected) return;
    const focused = document.activeElement instanceof HTMLElement && this.root.contains(document.activeElement)
      ? document.activeElement : null;
    const matches = this.filtered();
    const pages = Math.max(1, Math.ceil(matches.length / this.pageSize));
    this.page = Math.min(this.page, pages);
    const visible = matches.slice((this.page - 1) * this.pageSize, this.page * this.pageSize);
    this.setMetric("[data-total]", this.users.length);
    this.setMetric("[data-matched]", matches.length);
    this.setMetric("[data-selected-count]", this.selected.size);
    this.find("[data-selection-label]").textContent = this.selected.size ? `已选择 ${this.selected.size} 位（跨页保留）` : "尚未选择用户";
    this.find("[data-page-label]").textContent = `${matches.length} 位用户 · 第 ${this.page} / ${pages} 页`;
    const status = this.find("[data-status]");
    status.textContent = this.statusText;
    status.className = `directory-status${this.statusError ? " status-error" : ""}`;
    status.setAttribute("role", this.statusError ? "alert" : "status");
    this.root.setAttribute("aria-busy", String(this.busy));
    for (const control of this.root.querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLButtonElement>("input, select, button")) control.disabled = this.busy;
    for (const mode of ["cards", "table"]) this.find(`[data-action="${mode}"]`).setAttribute("aria-pressed", String(mode === this.view));
    const selectPage = this.find<HTMLInputElement>("[data-select-page]");
    const selectedOnPage = visible.filter(user => this.selected.has(user.id)).length;
    selectPage.checked = visible.length > 0 && selectedOnPage === visible.length;
    selectPage.indeterminate = selectedOnPage > 0 && selectedOnPage < visible.length;
    selectPage.disabled = this.busy || !visible.length;
    this.find<HTMLButtonElement>('[data-action="delete"]').disabled = this.busy || !this.selected.size;
    this.find<HTMLButtonElement>('[data-action="clear"]').disabled = this.busy || !this.selected.size;
    this.find<HTMLButtonElement>('[data-action="export"]').disabled = this.busy || !matches.length;
    this.find<HTMLButtonElement>('[data-action="previous"]').disabled = this.busy || this.page === 1;
    this.find<HTMLButtonElement>('[data-action="next"]').disabled = this.busy || this.page === pages;

    const domains = new Map<string, number>();
    for (const user of this.users) domains.set(domainOf(user), (domains.get(domainOf(user)) ?? 0) + 1);
    const chips = this.find(".domain-filters");
    const all = button("domain", `全部邮箱 ${this.users.length}`, "domain-chip");
    all.dataset.domain = "";
    all.setAttribute("aria-pressed", String(!this.domain));
    chips.replaceChildren(all);
    const rankedDomains = [...domains].sort((first, second) => second[1] - first[1]);
    const displayedDomains = rankedDomains.slice(0, 4);
    const activeDomain = rankedDomains.find(([domain]) => domain === this.domain);
    if (activeDomain && !displayedDomains.some(([domain]) => domain === this.domain)) displayedDomains.push(activeDomain);
    for (const [domain, count] of displayedDomains) {
      const chip = button("domain", `${domain} ${count}`, "domain-chip");
      chip.dataset.domain = domain;
      chip.setAttribute("aria-pressed", String(domain === this.domain));
      chips.append(chip);
    }
    for (const chip of chips.querySelectorAll("button")) chip.disabled = this.busy;

    const results = this.find("[data-results]");
    results.replaceChildren();
    if (!this.loaded && this.busy) {
      const skeletons = element("div", "user-cards skeleton-grid");
      skeletons.setAttribute("aria-hidden", "true");
      for (let index = 0; index < 3; index++) skeletons.append(element("div", "skeleton-card"));
      results.append(skeletons);
    } else if (!this.loaded) {
      const empty = element("div", "empty-state");
      empty.append(element("h3", "", "暂时无法同步交互目录"),
        element("p", "", "你可以继续使用下方的服务端用户列表，或重试同步。"), button("refresh", "重新同步"));
      results.append(empty);
    } else if (!matches.length) {
      const empty = element("div", "empty-state");
      empty.append(element("span", "empty-icon", this.users.length ? "⌕" : "✦"),
        element("h3", "", this.users.length ? "没有找到匹配的用户" : "为你的工作区添一点生气"),
        element("p", "", this.users.length ? "试试其他关键词或邮箱分类。" : "快速添加真实用户，或载入 8 位示例用户体验卡片、分页和批量操作。"));
      empty.append(button(this.users.length ? "reset" : "demo", this.users.length ? "清除筛选" : "载入 8 位示例用户", "button primary"));
      results.append(empty);
    } else if (this.view === "cards") {
      const grid = element("div", "user-cards");
      for (const user of visible) grid.append(this.userCard(user));
      results.append(grid);
    } else {
      const scroll = element("div", "table-scroll");
      const table = element("table", "interactive-table");
      table.innerHTML = `<caption class="sr-only">交互用户列表</caption><thead><tr><th>选择</th><th>用户</th><th>邮箱</th><th>操作</th></tr></thead>`;
      const body = element("tbody", "");
      for (const user of visible) {
        const row = element("tr", this.selected.has(user.id) ? "selected-row" : "");
        row.dataset.userCard = String(user.id);
        const selection = element("td", "");
        selection.append(this.checkbox(user));
        const identity = element("td", "");
        identity.append(this.profileLink(user));
        const email = element("td", "muted", user.email);
        const actions = element("td", "");
        actions.append(this.editButton(user));
        row.append(selection, identity, email, actions);
        body.append(row);
      }
      table.append(body);
      scroll.append(table);
      results.append(scroll);
    }
    for (const control of results.querySelectorAll<HTMLInputElement | HTMLButtonElement>("button, input")) control.disabled = this.busy;
    this.syncVisibility();
    if (focused && !focused.isConnected) {
      const replacement = [...this.root.querySelectorAll<HTMLElement>("[data-select-user], [data-domain], [data-action='edit']")].find(candidate =>
        (focused.dataset.selectUser !== undefined && candidate.dataset.selectUser === focused.dataset.selectUser) ||
        (focused.dataset.domain !== undefined && candidate.dataset.domain === focused.dataset.domain) ||
        (focused.dataset.action === "edit" && candidate.dataset.action === "edit" && candidate.dataset.userId === focused.dataset.userId),
      );
      replacement?.focus({ preventScroll: true });
    }
  }

  private checkbox(user: User): HTMLInputElement {
    const input = element("input", "user-checkbox");
    input.type = "checkbox";
    input.dataset.selectUser = String(user.id);
    input.checked = this.selected.has(user.id);
    input.setAttribute("aria-label", `选择 ${user.name}`);
    return input;
  }

  private profileLink(user: User): HTMLAnchorElement {
    const anchor = element("a", "user-name", user.name);
    anchor.href = `/users/${user.id}`;
    anchor.dataset.topcoatLink = "never";
    return anchor;
  }

  private editButton(user: User): HTMLButtonElement {
    const edit = button("edit", "快速编辑", "text-button");
    edit.dataset.userId = String(user.id);
    edit.setAttribute("aria-label", `编辑 ${user.name}`);
    return edit;
  }

  private userCard(user: User): HTMLElement {
    const card = element("article", `user-card${this.selected.has(user.id) ? " is-selected" : ""}`);
    card.dataset.userCard = String(user.id);
    const top = element("div", "user-card-top");
    const avatar = element("span", `avatar avatar-tone-${user.id % 4}`, Array.from(user.name)[0] ?? "?");
    avatar.setAttribute("aria-hidden", "true");
    top.append(avatar, this.checkbox(user));
    const email = element("p", "user-card-email", user.email);
    const foot = element("div", "user-card-footer");
    foot.append(element("span", "user-id", `#${String(user.id).padStart(3, "0")}`), this.editButton(user));
    card.append(top, this.profileLink(user), email, foot);
    return card;
  }

  private change(event: Event): void {
    const control = event.target;
    if (this.busy || !(control instanceof HTMLInputElement || control instanceof HTMLSelectElement)) return;
    if (control.matches("[data-sort]")) {
      this.sort = control.value as SortOrder;
      this.page = 1;
    } else if (control.matches("[data-page-size]")) {
      this.pageSize = Number(control.value) === 12 ? 12 : 6;
      savePreference("atelier.pageSize", String(this.pageSize));
      this.page = 1;
    } else if (control instanceof HTMLInputElement && control.matches("[data-select-page]")) {
      for (const user of this.filtered().slice((this.page - 1) * this.pageSize, this.page * this.pageSize)) {
        if (control.checked) this.selected.add(user.id);
        else this.selected.delete(user.id);
      }
    } else if (control instanceof HTMLInputElement && control.dataset.selectUser) {
      const id = Number(control.dataset.selectUser);
      if (control.checked) this.selected.add(id);
      else this.selected.delete(id);
    } else return;
    this.render();
  }

  private click(event: MouseEvent): void {
    if (this.busy || !(event.target instanceof Element)) return;
    const control = event.target.closest<HTMLButtonElement>("button[data-action]");
    if (!control || control.disabled) return;
    const action = control.dataset.action;
    if (action === "refresh") { void this.refresh(); return; }
    if (action === "export") { void this.feedback.exportUsers(control, this.filtered()); return; }
    if (action === "delete") { void this.removeSelected(); return; }
    if (action === "demo") { void this.addDemo(); return; }
    if (action === "create" || action === "edit") {
      const user = this.users.find(candidate => candidate.id === Number(control.dataset.userId));
      if (action === "edit" && !user) return;
      openEditor(user, saved => {
        this.users = [...this.users.filter(candidate => candidate.id !== saved.id), saved];
        this.setStatus(`已同步用户 #${saved.id}。`);
        this.render();
      }, this.feedback, this.controller.signal);
      return;
    }
    if (action === "cards" || action === "table") {
      this.view = action;
      savePreference("atelier.view", action);
    } else if (action === "domain") { this.domain = control.dataset.domain ?? ""; this.page = 1; }
    else if (action === "clear") this.selected.clear();
    else if (action === "previous") this.page--;
    else if (action === "next") this.page++;
    else if (action === "reset") {
      this.query = "";
      this.domain = "";
      this.page = 1;
      this.find<HTMLInputElement>("#interactive-search").value = "";
    }
    this.render();
  }

  private async refresh(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    this.setStatus("正在同步用户目录…");
    this.render();
    try {
      const users = await listUsers();
      if (this.controller.signal.aborted) return;
      this.users = users;
      this.loaded = true;
      this.selected = new Set([...this.selected].filter(id => users.some(user => user.id === id)));
      if (!users.some(user => domainOf(user) === this.domain)) this.domain = "";
      this.setStatus(`已同步 · ${new Date().toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit" })}`);
    } catch (error) { this.setStatus(`${errorMessage(error)} 点击刷新可重试。`, true); }
    finally { this.busy = false; this.render(); }
  }

  private async addDemo(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    this.setStatus("正在添加示例用户…");
    this.render();
    const results = await Promise.allSettled(demoUsers.map(input => createUser(input)));
    let failures = 0;
    for (const result of results) {
      if (result.status === "fulfilled") this.users.push(result.value);
      else failures++;
    }
    this.loaded = true;
    this.busy = false;
    this.feedback.invalidate();
    this.setStatus(`已添加 ${results.length - failures} 位示例用户${failures ? `，${failures} 位添加失败，可稍后手动添加。` : "，试试切换视图或快速编辑。"}`, failures > 0);
    this.render();
    this.feedback.notify(this.statusText, failures ? "error" : "success");
  }

  private async removeSelected(): Promise<void> {
    const ids = [...this.selected];
    if (!ids.length || !await confirmDeletion(ids.length, this.controller.signal) || this.controller.signal.aborted) return;
    this.busy = true;
    this.setStatus("正在删除所选用户…");
    this.render();
    const removed = new Set<number>();
    const failures: string[] = [];
    for (let offset = 0; offset < ids.length; offset += 4) {
      await Promise.all(ids.slice(offset, offset + 4).map(async id => {
        try { await deleteUser(id); removed.add(id); }
        catch (error) {
          if (error instanceof ApiError && error.status === 404) removed.add(id);
          else failures.push(`#${id}：${errorMessage(error)}`);
        }
      }));
    }
    this.users = this.users.filter(user => !removed.has(user.id));
    for (const id of removed) this.selected.delete(id);
    this.busy = false;
    this.feedback.invalidate();
    this.setStatus(failures.length ? `已移除 ${removed.size} 位，${failures.length} 位删除失败，已保留选择以便重试。${failures.join("；")}` : `已移除 ${removed.size} 位用户。`, failures.length > 0);
    this.render();
    this.feedback.notify(this.statusText, failures.length ? "error" : "success");
  }
}

export function mountDirectories(feedback: DirectoryFeedback): void {
  for (const [root, directory] of mounted) {
    if (!root.isConnected || !root.querySelector("[data-workbench]")) {
      directory.dispose();
      mounted.delete(root);
    }
  }
  for (const root of document.querySelectorAll<HTMLElement>("[data-directory-app]")) {
    let directory = mounted.get(root);
    if (!directory) {
      directory = new Directory(root, feedback);
      mounted.set(root, directory);
    }
    directory.syncVisibility();
  }
}
