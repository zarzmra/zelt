import "./styles.css";
import { App } from "./app";

new App().start().catch((error) => {
  console.error("Zelt failed to start", error);
});
