import React from "react";
import ReactDOM from "react-dom/client";
import "./styles.css";
import { App } from "./App";
import { Basket } from "./Basket";
import { MiniWindow } from "./Mini";

const root = ReactDOM.createRoot(document.getElementById("root")!);
root.render(
  <React.StrictMode>
    {location.hash === "#basket" ? (
      <Basket />
    ) : /^#(confirm|progress)\//.test(location.hash) ? (
      <MiniWindow route={location.hash.slice(1)} />
    ) : (
      <App />
    )}
  </React.StrictMode>,
);
