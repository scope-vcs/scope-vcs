export function requestRef(branch) {
  return `refs/requests/${branch}`;
}

export function fetchRefspec(branch, localRef) {
  return `+${requestRef(branch)}:${localRef}`;
}

export function readerRef(agentIndex, readerIndex, position) {
  return `refs/bench/${agentIndex}-${readerIndex}-${position}`;
}

export async function fetchedTipError(run, localRef, trees, position) {
  const tree = (await run(['rev-parse', '--verify', '-q', `${localRef}^{tree}`])).stdout;
  if (trees.indexOf(tree) >= position) return null;
  return `stale tip: fetched tree ${tree ? tree.slice(0, 12) : 'nothing'}, expected ${trees[position].slice(0, 12)} or a later push`;
}
