import { setComponent, setLogLevel } from '@nisaba/logger';
import { mount } from 'svelte';
import App from './App.svelte';
import { captureTokenFromLocation } from './dataLayer';

captureTokenFromLocation();

setComponent('web');
const debug = typeof localStorage !== 'undefined' && localStorage.getItem('nisaba_debug') === '1';
if (debug) setLogLevel('debug');

const app = mount(App, {
  target: document.getElementById('app')!,
});

export default app;
