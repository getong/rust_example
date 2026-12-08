import { useLayoutEffect, useState, version as reactVersion } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { HexColorInput, HexColorPicker } from "react-colorful";

const initialColor = "#285b45";
const initialName = "我的创意工作区";
const presetColors = [initialColor, "#5365c9", "#c15b78", "#ba641c"];
const mounted = new Map<HTMLElement, { root: Root; host: HTMLElement }>();
let pickerStyles: Node | undefined;

export function ReactDemo() {
  const [color, setColor] = useState(initialColor);
  const [name, setName] = useState(initialName);
  const [count, setCount] = useState(0);

  useLayoutEffect(() => {
    const styles = Array.from(document.head.querySelectorAll("style"))
      .find(style => style.textContent?.includes(".react-colorful"));
    if (styles) pickerStyles = styles.cloneNode(true);
    else if (pickerStyles) document.head.append(pickerStyles.cloneNode(true));
  }, []);

  function reset(): void {
    setColor(initialColor);
    setName(initialName);
    setCount(0);
  }

  return (
    <div className="react-demo" data-react-content="">
      <div className="section-heading">
        <div><p className="eyebrow">REACT / THIRD-PARTY COMPONENT</p><h2>调一抹颜色，看 React 即时响应。</h2></div>
        <span className="live-badge">React {reactVersion} · react-colorful</span>
      </div>
      <p className="description">拖动第三方颜色选择器，或输入色值和名称，右侧名片会实时更新。点击计数与重置也由 React 状态驱动。</p>
      <div className="react-demo-grid">
        <div className="react-demo-controls">
          <HexColorPicker color={color} onChange={setColor} aria-label="工作区主题颜色" />
          <label htmlFor="react-demo-color">十六进制色值</label>
          <HexColorInput id="react-demo-color" color={color} onChange={setColor} prefixed />
          <div className="react-demo-presets" role="group" aria-label="预设主题颜色">
            {presetColors.map(preset => (
              <button key={preset} type="button" style={{ backgroundColor: preset }}
                aria-label={`选择颜色 ${preset}`} aria-pressed={color.toLowerCase() === preset}
                onClick={() => setColor(preset)} />
            ))}
          </div>
          <label htmlFor="react-demo-name">预览名称</label>
          <input id="react-demo-name" value={name} maxLength={40} onChange={event => setName(event.target.value)} />
        </div>
        <div className="react-demo-preview" style={{ borderColor: color }}>
          <div className="react-demo-swatch" style={{ backgroundColor: color }} data-react-swatch="" />
          <p className="eyebrow">LIVE PREVIEW</p>
          <h3 data-react-name="">{name.trim() || "未命名工作区"}</h3>
          <p className="muted">颜色选择、色值输入与预设按钮共享同一个 React 状态。</p>
          <p>当前主题色：<code data-react-color="">{color.toUpperCase()}</code></p>
          <p role="status" aria-live="polite">已点击 <strong data-react-count="">{count}</strong> 次</p>
          <div className="react-demo-actions">
            <button type="button" className="button primary" onClick={() => setCount(previous => previous + 1)}>点击体验 React +1</button>
            <button type="button" className="button secondary" onClick={reset}>重置演示</button>
          </div>
        </div>
      </div>
    </div>
  );
}

export function mountReactDemos(): void {
  for (const [container, { root, host }] of mounted) {
    if (!container.isConnected || host.parentElement !== container) {
      root.unmount();
      mounted.delete(container);
    }
  }
  for (const container of document.querySelectorAll<HTMLElement>("[data-react-demo]")) {
    if (mounted.has(container)) continue;
    const host = document.createElement("div");
    container.replaceChildren(host);
    const root = createRoot(host);
    mounted.set(container, { root, host });
    root.render(<ReactDemo />);
  }
}
