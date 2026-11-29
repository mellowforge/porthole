import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { isMac } from "./platform";
import "./styles/tokens.css";
import "./styles/app.css";

if (isMac()) document.documentElement.dataset.platform = "mac";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
