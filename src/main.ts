import "./styles.css";
import { App } from "./app";

new App().start().catch((error) => {
  console.error("launcher failed to start", error);
});
