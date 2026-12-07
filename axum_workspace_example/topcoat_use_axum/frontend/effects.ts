type Cleanup = () => void;

const mountedCountUps = new WeakSet<Element>();
const mountedGlows = new WeakSet<Element>();
const mountedReveals = new WeakSet<Element>();
const mountedClocks = new WeakSet<Element>();
const mountedEditors = new WeakSet<Element>();
const numberAnimations = new WeakMap<HTMLElement, number>();

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function parseNumber(text: string): number | null {
  const match = text.trim().match(/-?\d+/);
  if (!match) return null;
  const value = Number(match[0]);
  return Number.isFinite(value) ? value : null;
}

function animateNumber(element: HTMLElement, target: number): void {
  const previous = numberAnimations.get(element);
  if (previous !== undefined) cancelAnimationFrame(previous);
  const from = parseNumber(element.textContent ?? "") ?? 0;
  const start = performance.now();
  const duration = 700;
  const tick = (now: number) => {
    const progress = clamp((now - start) / duration, 0, 1);
    const eased = 1 - Math.pow(1 - progress, 3);
    const value = Math.round(from + (target - from) * eased);
    element.textContent = String(value);
    if (progress < 1) {
      numberAnimations.set(element, requestAnimationFrame(tick));
    } else {
      element.textContent = String(target);
      numberAnimations.delete(element);
    }
  };
  numberAnimations.set(element, requestAnimationFrame(tick));
}

function mountCountUps(root: ParentNode): void {
  const candidates: HTMLElement[] = [];
  if (root instanceof HTMLElement && root.matches("[data-countup]")) candidates.push(root);
  candidates.push(...Array.from(root.querySelectorAll<HTMLElement>("[data-countup]")));
  for (const element of candidates) {
    if (mountedCountUps.has(element)) continue;
    const target = parseNumber(element.dataset.countup ?? element.textContent ?? "");
    if (target === null) continue;
    mountedCountUps.add(element);
    element.textContent = "0";
    requestAnimationFrame(() => animateNumber(element, target));
  }
}

function mountPointerGlow(root: ParentNode): Cleanup {
  const cards: HTMLElement[] = [];
  const selector = ".metric, .user-card, .feature-card, .welcome-card, .profile-preview, .panel.interactive-directory";
  if (root instanceof HTMLElement && root.matches(selector)) cards.push(root);
  cards.push(...Array.from(root.querySelectorAll<HTMLElement>(selector)));
  const cleanups: Cleanup[] = [];
  for (const card of cards) {
    if (mountedGlows.has(card)) continue;
    mountedGlows.add(card);
    card.classList.add("fx-glow");
    const onMove = (event: PointerEvent) => {
      const rect = card.getBoundingClientRect();
      const x = ((event.clientX - rect.left) / rect.width) * 100;
      const y = ((event.clientY - rect.top) / rect.height) * 100;
      card.style.setProperty("--fx-x", `${x}%`);
      card.style.setProperty("--fx-y", `${y}%`);
      card.style.setProperty("--fx-opacity", "1");
    };
    const onLeave = () => card.style.setProperty("--fx-opacity", "0");
    card.addEventListener("pointermove", onMove);
    card.addEventListener("pointerleave", onLeave);
    cleanups.push(() => {
      card.removeEventListener("pointermove", onMove);
      card.removeEventListener("pointerleave", onLeave);
    });
  }
  return () => cleanups.forEach(run => run());
}

function mountReveal(root: ParentNode): void {
  const items: HTMLElement[] = [];
  const selector = ".metric, .welcome-card, .panel, .feature-card, .user-card";
  if (root instanceof HTMLElement && root.matches(selector)) items.push(root);
  items.push(...Array.from(root.querySelectorAll<HTMLElement>(selector)));
  const fresh = items.filter(item => !mountedReveals.has(item));
  for (const item of fresh) {
    mountedReveals.add(item);
    item.classList.add("fx-reveal");
  }
  if (!fresh.length) return;
  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (reduceMotion) {
    for (const item of fresh) item.classList.add("is-visible");
    return;
  }
  const observer = new IntersectionObserver(entries => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      (entry.target as HTMLElement).classList.add("is-visible");
      observer.unobserve(entry.target);
    }
  }, { threshold: 0.12 });
  fresh.forEach((item, index) => {
    item.style.transitionDelay = `${Math.min(index * 45, 260)}ms`;
    observer.observe(item);
  });
}

function mountLiveClock(root: ParentNode): void {
  const slot = root instanceof HTMLElement && root.matches("[data-live-clock]")
    ? root
    : root.querySelector<HTMLElement>("[data-live-clock]");
  if (!slot || mountedClocks.has(slot)) return;
  mountedClocks.add(slot);
  const render = () => {
    slot.textContent = new Intl.DateTimeFormat("zh-CN", {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false,
    }).format(new Date());
  };
  render();
  window.setInterval(render, 1000);
}

function setText(root: ParentNode, selector: string, value: string): void {
  const node = root.querySelector<HTMLElement>(selector);
  if (node) node.textContent = value;
}

function mountEditorEnhancer(root: ParentNode): void {
  const forms: HTMLFormElement[] = [];
  if (root instanceof HTMLFormElement && root.matches("[data-user-form]")) forms.push(root);
  forms.push(...Array.from(root.querySelectorAll<HTMLFormElement>("[data-user-form]")));
  for (const form of forms) {
    if (mountedEditors.has(form) || form.closest("[data-workbench]")) continue;
    const name = form.elements.namedItem("name");
    const email = form.elements.namedItem("email");
    if (!(name instanceof HTMLInputElement) || !(email instanceof HTMLInputElement)) continue;
    mountedEditors.add(form);
    const panel = form.closest(".editor-grid");
    const meter = document.createElement("div");
    meter.className = "editor-live-meter";
    meter.innerHTML = `
      <div class="editor-live-top"><span data-editor-progress>资料完整度 0 / 2</span><span data-editor-chars>0 字</span></div>
      <div class="editor-live-track"><i data-editor-bar></i></div>
      <p class="field-hint" data-editor-hint>输入后右侧名片会实时变化。</p>`;
    form.querySelector(".form-actions")?.before(meter);
    const render = () => {
      const nameValue = name.value.trim();
      const emailValue = email.value.trim();
      const complete = Number(Boolean(nameValue)) + Number(Boolean(emailValue) && email.validity.valid);
      const bar = meter.querySelector<HTMLElement>("[data-editor-bar]");
      if (bar) bar.style.width = `${(complete / 2) * 100}%`;
      setText(meter, "[data-editor-progress]", `资料完整度 ${complete} / 2`);
      setText(meter, "[data-editor-chars]", `${name.value.length + email.value.length} 字`);
      const avatar = panel?.querySelector<HTMLElement>(".preview-avatar");
      if (avatar) avatar.textContent = Array.from(nameValue)[0] ?? "＋";
      const hint = meter.querySelector<HTMLElement>("[data-editor-hint]");
      if (hint) {
        hint.textContent = !nameValue
          ? "先填写姓名，名片会立刻回应你的输入。"
          : !emailValue
            ? "再补上邮箱，就可以保存这份资料。"
            : email.validity.valid
              ? `看起来不错：${nameValue} · ${emailValue}`
              : "邮箱格式还差一点，再检查一下 @ 和域名。";
      }
      panel?.classList.toggle("is-ready", complete === 2);
    };
    form.addEventListener("input", render);
    render();
  }
}

export function mountEffects(root: ParentNode = document): void {
  mountCountUps(root);
  mountPointerGlow(root);
  mountReveal(root);
  mountLiveClock(root);
  mountEditorEnhancer(root);
}
