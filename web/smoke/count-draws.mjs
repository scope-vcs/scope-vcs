export function countDraws() {
  const performedWork = 1
  globalThis.__scopeDraws = {}
  const count = (fiber) => {
    for (let node = fiber; node; node = node.sibling) {
      const name = node.type?.name ?? node.type?.type?.name
      if (name && node !== node.alternate && node.flags & performedWork) globalThis.__scopeDraws[name] = (globalThis.__scopeDraws[name] ?? 0) + 1
      if (node.child !== node.alternate?.child) count(node.child)
    }
  }
  globalThis.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    renderers: new Map(),
    inject: () => 1,
    onCommitFiberUnmount() {},
    onPostCommitFiberRoot() {},
    onCommitFiberRoot: (_renderer, root) => count(root.current),
  }
}
