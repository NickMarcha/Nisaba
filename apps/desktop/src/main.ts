import { invoke } from '@tauri-apps/api/core';
import { setComponent, setLogLevel, setLogWriter } from '@nisaba/logger';
import { mount } from 'svelte';
import App from './App.svelte';
import { checkForUpdate } from './updater';

setComponent('desktop');
if (import.meta.env.DEV) setLogLevel('debug');
setLogWriter((line) => {
  invoke('log_from_frontend', { line }).catch(() => {});
});

const app = mount(App, {
  target: document.getElementById('app')!,
});

setTimeout(() => void checkForUpdate(), 5000);

export default app;
