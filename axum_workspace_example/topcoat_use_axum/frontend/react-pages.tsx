import { useEffect, useState } from "react";
import { Link, NavLink, Outlet, useLocation, useOutletContext, useParams, useSearchParams } from "react-router";
import { getUser, listUsers } from "./api";
import type { User } from "./api";
import { errorMessage } from "./editor";

interface WorkspaceContext {
  users: User[];
  loading: boolean;
  error: string;
  refresh(): void;
}

function useWorkspace(): WorkspaceContext {
  return useOutletContext<WorkspaceContext>();
}

export function WorkspaceLayout() {
  const [users, setUsers] = useState<User[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  const location = useLocation();

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    void listUsers().then(data => {
      if (active) setUsers(data);
    }).catch(reason => {
      if (active) setError(errorMessage(reason));
    }).finally(() => {
      if (active) setLoading(false);
    });
    return () => { active = false; };
  }, [revision]);

  useEffect(() => {
    const path = location.pathname.replace(/\/+$/, "") || "/";
    const title = path === "/palette" ? "调色板"
      : /^\/users\/[^/]+$/.test(path) ? "用户详情"
      : path === "/users" ? "用户列表"
      : path === "/" ? "工作区概览" : "页面未找到";
    document.title = `${title} · React · Atelier`;
    document.querySelector<HTMLElement>("[data-react-page]")?.focus({ preventScroll: true });
    window.scrollTo(0, 0);
  }, [location.pathname]);

  const context: WorkspaceContext = { users, loading, error, refresh: () => setRevision(value => value + 1) };
  return (
    <div data-react-router-content="">
      <div className="heading-row">
        <div className="page-heading"><p className="eyebrow">REACT ROUTER / WORKSPACE</p><h1>一个工作区，多个 React 页面。</h1>
          <p className="description">在概览、用户目录与调色板之间切换，地址栏和浏览器历史同步更新。</p></div>
        <span className="live-badge">React Router 已启用</span>
      </div>
      <nav className="react-route-tabs" aria-label="React 页面导航">
        <NavLink to="/" end>工作区概览</NavLink>
        <NavLink to="/users">用户列表</NavLink>
        <NavLink to="/palette">交互调色板</NavLink>
      </nav>
      <div data-react-page="" tabIndex={-1}><Outlet context={context} /></div>
    </div>
  );
}

function LoadStatus() {
  const { loading, error, refresh } = useWorkspace();
  if (loading) return <p className="notice" role="status">正在从 Axum API 加载用户…</p>;
  if (error) return <div className="notice error" role="alert">{error} <button className="button secondary" type="button" onClick={refresh}>重新加载</button></div>;
  return null;
}

export function OverviewPage() {
  const { users, loading, error } = useWorkspace();
  const domains = new Set(users.map(user => user.email.split("@")[1]).filter(Boolean));
  return (
    <div data-react-overview="">
      <LoadStatus />
      <div className="metrics">
        <article className="metric"><p>工作区用户</p><strong>{loading || error ? "—" : users.length}</strong><span>读取同一套 Axum JSON API</span></article>
        <article className="metric"><p>邮箱域名</p><strong>{loading || error ? "—" : domains.size}</strong><span>按当前用户数据实时统计</span></article>
        <article className="metric"><p>React 页面</p><strong>4</strong><span>概览、列表、详情与调色板</span></article>
      </div>
      <section className="welcome-card"><div><p className="eyebrow">EXPLORE YOUR WORKSPACE</p><h2>从一个页面，走进完整工作区。</h2>
        <p>查看真实用户，打开动态详情页，或试试第三方 React 颜色选择器。</p>
        <div className="react-demo-actions"><Link className="button primary" to="/users">浏览用户 →</Link><Link className="button secondary" to="/palette">打开调色板</Link></div>
      </div></section>
    </div>
  );
}

export function UsersPage() {
  const { users, loading, error, refresh } = useWorkspace();
  const [params, setParams] = useSearchParams();
  const query = params.get("q") ?? "";
  const keyword = query.trim().toLowerCase();
  const matches = users.filter(user => `${user.name}\n${user.email}`.toLowerCase().includes(keyword));
  return (
    <section className="panel react-route-panel" data-react-users="">
      <div className="section-heading"><div><p className="eyebrow">PEOPLE / API DATA</p><h2>React 用户列表</h2></div>
        <button className="button secondary" type="button" disabled={loading} onClick={refresh}>刷新数据</button></div>
      <LoadStatus />
      <label className="react-search-label" htmlFor="react-user-search">搜索姓名或邮箱</label>
      <input className="react-search-input" id="react-user-search" type="search" maxLength={120} value={query}
        placeholder="搜索条件同步到地址栏…" onChange={event => {
          const next = new URLSearchParams(params);
          if (event.target.value) next.set("q", event.target.value);
          else next.delete("q");
          setParams(next, { replace: true });
        }} />
      {!loading && !error && <>
        <p className="muted" role="status">匹配 {matches.length} / {users.length} 位用户</p>
        {matches.length ? <div className="react-user-grid">{matches.map(user => (
          <article className="react-user-card" key={user.id}>
            <span className="avatar">{Array.from(user.name)[0] ?? "?"}</span><h3>{user.name}</h3><p className="muted">{user.email}</p>
            <Link className="button secondary" to={{ pathname: `/users/${user.id}`, search: params.toString() ? `?${params}` : "" }}>查看 React 详情 →</Link>
          </article>
        ))}</div> : <div className="react-empty"><h3>{users.length ? "没有匹配的用户" : "工作区还没有用户"}</h3>
          <p className="muted">{users.length ? "换个关键词试试。" : "可以先在现有用户管理页面创建用户或载入示例数据。"}</p>
          <a className="button secondary" href="/users" data-topcoat-link="never">打开用户管理</a></div>}
      </>}
    </section>
  );
}

type DetailState = { status: "loading" } | { status: "ready"; user: User } | { status: "error"; message: string };

export function UserDetailPage() {
  const { userId = "" } = useParams();
  const [params] = useSearchParams();
  const [state, setState] = useState<DetailState>({ status: "loading" });
  const [revision, setRevision] = useState(0);
  const id = Number(userId);

  useEffect(() => {
    let active = true;
    if (!/^[1-9]\d*$/.test(userId) || !Number.isSafeInteger(id)) {
      setState({ status: "error", message: "用户编号无效，请返回列表选择用户。" });
      return;
    }
    setState({ status: "loading" });
    void getUser(id).then(user => {
      if (active) setState({ status: "ready", user });
    }).catch(reason => {
      if (active) setState({ status: "error", message: errorMessage(reason) });
    });
    return () => { active = false; };
  }, [userId, id, revision]);

  return (
    <section className="panel react-route-panel" data-react-user-detail="">
      <Link to={{ pathname: "/users", search: params.toString() ? `?${params}` : "" }}>← 返回用户列表</Link>
      <div className="section-heading"><div><p className="eyebrow">PEOPLE / DYNAMIC ROUTE</p><h2>用户详情</h2></div><span className="muted">用户 #{userId}</span></div>
      {state.status === "loading" && <p role="status">正在加载用户资料…</p>}
      {state.status === "error" && <div className="notice error" role="alert">{state.message} <button type="button" className="button secondary" onClick={() => setRevision(value => value + 1)}>重试</button></div>}
      {state.status === "ready" && <div className="react-user-profile"><span className="avatar large">{Array.from(state.user.name)[0] ?? "?"}</span>
        <h3>{state.user.name}</h3><p>{state.user.email}</p><p className="muted">通过动态路由参数向 Axum 请求此用户的最新资料。</p>
        <a className="button primary" href={`/users/${state.user.id}/edit`} data-topcoat-link="never">编辑用户资料</a>
      </div>}
    </section>
  );
}

export function NotFoundPage() {
  return <section className="panel react-route-panel" data-react-not-found=""><p className="eyebrow">404 / REACT ROUTER</p><h2>没有找到这个 React 页面</h2>
    <p className="muted">检查地址，或返回工作区继续浏览。</p><Link className="button primary" to="/">返回工作区概览</Link></section>;
}
