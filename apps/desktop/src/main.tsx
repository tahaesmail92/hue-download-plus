import React from "react";
import ReactDOM from "react-dom/client";
import "./styles.css";
import { App } from "./App";
import { Basket } from "./Basket";

const root = ReactDOM.createRoot(document.getElementById("root")!);
root.render(
  <React.StrictMode>{location.hash === "#basket" ? <Basket /> : <App />}</React.StrictMode>,
);
