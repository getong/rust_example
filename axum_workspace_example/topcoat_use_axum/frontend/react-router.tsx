import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { BrowserRouter, Route, Routes } from "react-router";
import { ReactDemo } from "./react-demo";
import { NotFoundPage, OverviewPage, UserDetailPage, UsersPage, WorkspaceLayout } from "./react-pages";

const mounted = new Map<HTMLElement, { root: Root; host: HTMLElement }>();

function ReactWorkspace() {
  return (
    <BrowserRouter basename="/react">
      <Routes>
        <Route element={<WorkspaceLayout />}>
          <Route index element={<OverviewPage />} />
          <Route path="users" element={<UsersPage />} />
          <Route path="users/:userId" element={<UserDetailPage />} />
          <Route path="palette" element={<section className="panel"><ReactDemo /></section>} />
          <Route path="*" element={<NotFoundPage />} />
        </Route>
      </Routes>
    </BrowserRouter>
  );
}

export function mountReactWorkspaces(): void {
  for (const [container, { root, host }] of mounted) {
    if (!container.isConnected || host.parentElement !== container) {
      root.unmount();
      mounted.delete(container);
    }
  }
  for (const container of document.querySelectorAll<HTMLElement>("[data-react-workspace]")) {
    if (mounted.has(container)) continue;
    const host = document.createElement("div");
    container.replaceChildren(host);
    const root = createRoot(host);
    mounted.set(container, { root, host });
    root.render(<ReactWorkspace />);
  }
}
