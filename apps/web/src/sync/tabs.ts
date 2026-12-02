// One writing tab per browser profile, server and workspace.
//
// Only one tab may write the IndexedDB database and send changes: two tabs
// that both edit offline would each store their own snapshot and lose the
// other's edits. The tab that holds a Web Lock is the writer. Every other tab
// is read-only: it loads what the writer stored, connects to the server for
// live updates, and shows a notice. It also waits in the lock's queue, so when
// the writer closes, the next tab in line becomes the writer without a reload.
//
// "Edit in this tab" asks the writer over a BroadcastChannel to hand over. The
// writer flushes to IndexedDB, closes its connection, releases the lock and
// becomes read-only; the asking tab, first in the queue, gets the lock.
//
// Followers are not fed by the writer. Each tab has its own connection, which
// is simpler and keeps working if the writer tab is frozen in the background.
//
// Without the Web Locks API (old browsers, or pages served over plain http
// from another host, which is not a secure context) every tab is a writer, as
// before this existed.

export type Role = 'writer' | 'reader';

export class TabRole {
  role: Role = 'reader';
  private name: string;
  private release: (() => void) | null = null;
  private channel: BroadcastChannel | null = null;
  private onChange: (role: Role) => Promise<void> | void = () => {};
  /** Called on the writer before it gives up the lock, to flush and close. */
  private beforeHandover: () => Promise<void> = async () => {};
  private waiting = false;
  private stopped = false;

  constructor(name: string) {
    this.name = name;
  }

  static supported(): boolean {
    return typeof navigator !== 'undefined' && !!navigator.locks;
  }

  /** Find out this tab's role. `onChange` runs with the first role and on every change. */
  async start(opts: { onChange: (role: Role) => Promise<void> | void; beforeHandover: () => Promise<void> }): Promise<Role> {
    this.onChange = opts.onChange;
    this.beforeHandover = opts.beforeHandover;
    if (!TabRole.supported()) {
      this.role = 'writer';
      await this.onChange('writer');
      return this.role;
    }
    if (typeof BroadcastChannel !== 'undefined') {
      this.channel = new BroadcastChannel(this.name);
      this.channel.onmessage = (ev) => {
        if (ev.data === 'handover' && this.role === 'writer') void this.handOver();
      };
    }
    const got = await this.tryLock();
    if (got) {
      this.role = 'writer';
    } else {
      this.role = 'reader';
      this.wait();
    }
    await this.onChange(this.role);
    return this.role;
  }

  /** Ask the writer tab to hand over. This tab becomes the writer when it does. */
  requestWrite() {
    this.channel?.postMessage('handover');
  }

  stop() {
    this.stopped = true;
    this.release?.();
    this.channel?.close();
  }

  private tryLock(): Promise<boolean> {
    return new Promise((resolve) => {
      void navigator.locks.request(this.name, { ifAvailable: true }, (lock) => {
        if (!lock) {
          resolve(false);
          return;
        }
        resolve(true);
        return new Promise<void>((r) => (this.release = r));
      });
    });
  }

  /** Queue for the lock; when granted, become the writer. */
  private wait() {
    if (this.waiting || this.stopped) return;
    this.waiting = true;
    void navigator.locks.request(this.name, async () => {
      this.waiting = false;
      if (this.stopped) return;
      this.role = 'writer';
      const held = new Promise<void>((r) => (this.release = r));
      await this.onChange('writer');
      await held;
    });
  }

  private async handOver() {
    if (this.role !== 'writer' || !this.release) return;
    try {
      await this.beforeHandover();
    } catch (e) {
      // Hand over anyway: the other tab asked, and holding on would leave both stuck.
      console.warn('nisaba: closing before hand-over failed', e);
    }
    this.role = 'reader';
    const release = this.release;
    this.release = null;
    // Queue first, then release: the tab that asked is already in the queue, so it goes first.
    this.wait();
    release();
    await this.onChange('reader');
  }
}
