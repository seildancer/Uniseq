export function trackEditorActivity({ root, pageId, register, unregister, save, refresh }) {
  let generation = 0;
  let session = null;

  function focus() {
    generation += 1;
    if (session) return session.ready;
    const args = { root: root.replaceAll("\\", "/"), pageId, editorId: crypto.randomUUID() };
    const current = { args, ready: null };
    session = current;
    current.ready = (async () => {
      try {
        const revision = await register(args);
        if (await refresh(revision) !== false) return true;
      } catch (error) {
        console.error(error);
      }
      session = null;
      await unregister(args).catch(console.error);
      return false;
    })();
    return current.ready;
  }

  async function leave(closing = false) {
    const blur = ++generation;
    const current = session;
    await current?.ready;
    if (blur !== generation) return;
    try {
      const saved = await save();
      if (!saved && !closing) return;
    } catch (error) {
      if (!closing) throw error;
      console.error(error);
    }
    if (blur !== generation || !current || session !== current) return;
    session = null;
    await unregister(current.args);
  }

  return { focus, blur: () => leave(), close: () => leave(true) };
}
