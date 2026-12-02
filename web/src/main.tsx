import React, { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import AdminPanel, { GROUP_ADMIN_ROUTE, GroupAdminPage } from "./components/AdminPanel";
import "./index.css";

const currentRoute = () => window.location.hash.replace(/^#\/?/, "");

/** 极简路由：`#admin` 超级管理后台，`#group-admin` 分组管理面板（沿用市场登录态），其余进入市场。 */
function Root() {
  const [route, setRoute] = useState(currentRoute());
  useEffect(() => {
    const onHash = () => setRoute(currentRoute());
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);
  if (route === "admin") return <AdminPanel />;
  if (route === GROUP_ADMIN_ROUTE) return <GroupAdminPage />;
  return <App />;
}

createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Root />
  </React.StrictMode>,
);
