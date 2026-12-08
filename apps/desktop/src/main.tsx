import React from "react";
import ReactDOM from "react-dom/client";
import "@fontsource-variable/ibm-plex-sans/wght.css";
import App from "./App";
import { I18nProvider } from "./i18n";
import "./styles/tokens.css";
import "./styles/base.css";
import { applyStoredTheme } from "./theme/apply";
import { ThemeProvider } from "./theme/ThemeProvider";
import { ToastProvider } from "./ui";

applyStoredTheme();

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <I18nProvider>
      <ThemeProvider>
        <ToastProvider>
          <App />
        </ToastProvider>
      </ThemeProvider>
    </I18nProvider>
  </React.StrictMode>
);
