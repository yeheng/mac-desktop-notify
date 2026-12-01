import { createApp } from "vue";
import App from "./App.vue";
import { initStore } from "./winStore";
import "./tokens.css";

const app = createApp(App);
app.mount("#app");
void initStore();
