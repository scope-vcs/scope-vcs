import { useStableCallback } from '@/lib/use-stable-callback'
import { memo, type ReactNode, useMemo, useState } from 'react'
import { BlockSkeleton, TextSkeleton, type TextSkeletonLength } from '@/components/ui/skeleton'
import { VisibilityBadge, VisibilityLegend } from '@/components/visibility-badge'
import { cn } from '@/lib/utils'
import { ChevronRight, File, Folder, FolderOpen } from 'lucide-react'
import {
  buildFileSystemTree,
  ancestorFolderKeys,
  normalizeFilePath,
  folderVisibility,
  type FileSystemTreeFileBase,
  type FileSystemTreeNode,
} from './file-system-tree-model'

const VISIBLE_TREE_COLUMNS = 'grid-cols-[minmax(0,1fr)_auto_20px]'
const HIDDEN_VISIBILITY_TREE_COLUMNS = 'grid-cols-[minmax(0,1fr)_auto]'

function treeColumnsClassName(showVisibility: boolean) {
  return showVisibility ? VISIBLE_TREE_COLUMNS : HIDDEN_VISIBILITY_TREE_COLUMNS
}

const TREE_HEADER_CLASS =
  'hidden gap-3 px-3 pb-1.5 pt-1 text-xs font-medium text-muted-foreground sm:grid sm:items-center'
const TREE_ROW_CLASS =
  'grid min-h-8 items-center gap-1.5 rounded-sm px-2 text-[13px] transition-colors hover:bg-accent/70'
const TREE_ROW_SELECTED_CLASS =
  'grid min-h-8 items-center gap-1.5 rounded-sm px-2 text-[13px] transition-colors bg-accent font-medium hover:bg-accent'
const TREE_ITEM_CLASS =
  'flex min-w-0 items-center gap-1.5 self-stretch rounded-sm text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring'
const TREE_FOLDER_ITEM_CLASS = `${TREE_ITEM_CLASS} col-span-2`
const CHEVRON_COLLAPSED_CLASS = 'size-3.5 transition-transform'
const CHEVRON_EXPANDED_CLASS = 'size-3.5 transition-transform rotate-90'
const EMPTY_ANCESTOR_KEYS: ReadonlySet<string> = new Set()
const PENDING_TREE_ROWS: { id: string, length: TextSkeletonLength }[] = [
  { id: 'first', length: 'medium' },
  { id: 'second', length: 'long' },
  { id: 'third', length: 'short' },
  { id: 'fourth', length: 'long' },
  { id: 'fifth', length: 'medium' },
  { id: 'sixth', length: 'long' },
]

export function FileSystemTreeSkeleton({
  metaColumnLabel,
  showVisibility = true,
}: {
  metaColumnLabel: ReactNode
  showVisibility?: boolean
}) {
  const columnsClassName = treeColumnsClassName(showVisibility)
  return (
    <div>
      {metaColumnLabel !== null && (
        <div className={cn(TREE_HEADER_CLASS, columnsClassName)}>
          <div>Path</div>
          <div>{metaColumnLabel}</div>
          {showVisibility && <div />}
        </div>
      )}
      <ul className="px-1">
        {PENDING_TREE_ROWS.map(({ id, length }) => (
          <li className={cn(TREE_ROW_CLASS, columnsClassName)} key={id}>
            <div className="flex min-w-0 items-center gap-2">
              <BlockSkeleton className="size-4 shrink-0" />
              <TextSkeleton length={length} size="meta" />
            </div>
            <div />
            {showVisibility && <BlockSkeleton className="size-3.5 rounded-full" />}
          </li>
        ))}
      </ul>
      {showVisibility && (
        <div className="px-3 pt-4 pb-2"><TextSkeleton length="medium" size="meta" /></div>
      )}
    </div>
  )
}

export function FileSystemTree<TFile extends FileSystemTreeFileBase>({
  expandFolders = false,
  files,
  renderFileMeta,
  metaColumnLabel = null,
  onActivateFile,
  onPrefetchFile,
  onSelectFile,
  selectedFilePath = null,
  showVisibility,
}: {
  expandFolders?: boolean
  files: TFile[]
  renderFileMeta?: (file: TFile) => ReactNode
  metaColumnLabel?: ReactNode
  onActivateFile?: (file: TFile) => void
  onPrefetchFile?: (file: TFile) => void
  onSelectFile?: (file: TFile) => void
  selectedFilePath?: string | null
  showVisibility: boolean
}) {
  const root = useMemo(() => buildFileSystemTree(files), [files])
  const treeKey = useMemo(
    () => files.map((file) => normalizeFilePath(file.path)).join('\0'),
    [files],
  )
  const columnsClassName = treeColumnsClassName(showVisibility)

  return (
    <FileSystemTreeRows
      columnsClassName={columnsClassName}
      expandFolders={expandFolders}
      renderFileMeta={renderFileMeta}
      key={treeKey}
      onActivateFile={onActivateFile}
      onPrefetchFile={onPrefetchFile}
      onSelectFile={onSelectFile}
      root={root}
      selectedFilePath={selectedFilePath}
      showVisibility={showVisibility}
      metaColumnLabel={metaColumnLabel}
    />
  )
}

function FileSystemTreeRows<TFile extends FileSystemTreeFileBase>({
  columnsClassName,
  expandFolders,
  renderFileMeta,
  metaColumnLabel,
  onActivateFile,
  onPrefetchFile,
  onSelectFile,
  root,
  selectedFilePath,
  showVisibility,
}: {
  columnsClassName: string
  expandFolders: boolean
  renderFileMeta?: (file: TFile) => ReactNode
  metaColumnLabel: ReactNode
  onActivateFile?: (file: TFile) => void
  onPrefetchFile?: (file: TFile) => void
  onSelectFile?: (file: TFile) => void
  root: Extract<FileSystemTreeNode<TFile>, { type: 'folder' }>
  selectedFilePath: string | null
  showVisibility: boolean
}) {
  const [folderState, setFolderState] = useState<FolderState>(() => ({
    collapsedForSelection: new Map(),
    expanded: new Set(expandFolders ? folderKeys(root) : []),
  }))
  const selectedPath = useMemo(
    () => (selectedFilePath ? normalizeFilePath(selectedFilePath) : ''),
    [selectedFilePath],
  )
  const selectedAncestorKeys = useMemo(
    () => (selectedPath ? new Set(ancestorFolderKeys(selectedPath)) : EMPTY_ANCESTOR_KEYS),
    [selectedPath],
  )
  const toggleFolder = useStableCallback((key: string) => {
    setFolderState((current) => {
      const next: FolderState = {
        collapsedForSelection: new Map(current.collapsedForSelection),
        expanded: new Set(current.expanded),
      }
      if (folderIsCollapsed(current, key, selectedAncestorKeys, selectedPath)) {
        next.expanded.add(key)
        next.collapsedForSelection.delete(key)
      } else {
        next.expanded.delete(key)
        if (selectedAncestorKeys.has(key)) {
          next.collapsedForSelection.set(key, selectedPath)
        }
      }
      return next
    })
  })

  return (
    <div>
      {metaColumnLabel !== null && (
        <div className={cn(TREE_HEADER_CLASS, columnsClassName)}>
          <div>Path</div>
          <div>{metaColumnLabel}</div>
          {showVisibility && (
            <div className="text-center">
              <span className="sr-only">Visibility</span>
            </div>
          )}
        </div>
      )}
      <ul className="px-1">
        {root.children.map((node) => (
          <TreeNodeBranch
            columnsClassName={columnsClassName}
            depth={0}
            folderState={folderState}
            key={node.key}
            node={node}
            onActivateFile={onActivateFile}
            onPrefetchFile={onPrefetchFile}
            onSelectFile={onSelectFile}
            onToggleFolder={toggleFolder}
            renderFileMeta={renderFileMeta}
            selectedAncestorKeys={selectedAncestorKeys}
            selectedPath={selectedPath}
            showVisibility={showVisibility}
          />
        ))}
      </ul>
      {showVisibility ? <div className="px-3 pt-4 pb-2"><VisibilityLegend /></div> : null}
    </div>
  )
}

function TreeNodeBranch<TFile extends FileSystemTreeFileBase>({
  columnsClassName,
  depth,
  folderState,
  node,
  onActivateFile,
  onPrefetchFile,
  onSelectFile,
  onToggleFolder,
  renderFileMeta,
  selectedAncestorKeys,
  selectedPath,
  showVisibility,
}: {
  columnsClassName: string
  depth: number
  folderState: FolderState
  node: FileSystemTreeNode<TFile>
  onActivateFile?: (file: TFile) => void
  onPrefetchFile?: (file: TFile) => void
  onSelectFile?: (file: TFile) => void
  onToggleFolder: (key: string) => void
  renderFileMeta?: (file: TFile) => ReactNode
  selectedAncestorKeys: ReadonlySet<string>
  selectedPath: string
  showVisibility: boolean
}) {
  if (node.type === 'file') {
    return (
      <FileSystemTreeFileRow
        columnsClassName={columnsClassName}
        depth={depth}
        node={node}
        onActivateFile={onActivateFile}
        onPrefetchFile={onPrefetchFile}
        onSelectFile={onSelectFile}
        renderFileMeta={renderFileMeta}
        selected={selectedPath !== '' && selectedPath === node.path}
        showVisibility={showVisibility}
      />
    )
  }

  const containsSelection = selectedAncestorKeys.has(node.key)
  return (
    <FileSystemTreeFolderRow
      columnsClassName={columnsClassName}
      depth={depth}
      folderState={folderState}
      node={node}
      onActivateFile={onActivateFile}
      onPrefetchFile={onPrefetchFile}
      onSelectFile={onSelectFile}
      onToggleFolder={onToggleFolder}
      renderFileMeta={renderFileMeta}
      selectedAncestorKeys={containsSelection ? selectedAncestorKeys : EMPTY_ANCESTOR_KEYS}
      selectedPath={containsSelection ? selectedPath : ''}
      showVisibility={showVisibility}
    />
  )
}

function rowStyle(depth: number) {
  const indent = depth * 1.25
  return { paddingInlineStart: `${0.5 + indent}rem`, minWidth: `${6.75 + indent}rem` }
}

type FileRowProps<TFile extends FileSystemTreeFileBase> = {
  columnsClassName: string
  depth: number
  node: Extract<FileSystemTreeNode<TFile>, { type: 'file' }>
  onActivateFile?: (file: TFile) => void
  onPrefetchFile?: (file: TFile) => void
  onSelectFile?: (file: TFile) => void
  renderFileMeta?: (file: TFile) => ReactNode
  selected: boolean
  showVisibility: boolean
}

const FileSystemTreeFileRow = memo(function FileSystemTreeFileRow<TFile extends FileSystemTreeFileBase>({
  columnsClassName,
  depth,
  node,
  onActivateFile,
  onPrefetchFile,
  onSelectFile,
  renderFileMeta,
  selected,
  showVisibility,
}: FileRowProps<TFile>) {
  const label = <FilePathLabel name={node.name} path={node.path} />
  const rowClassName = `${selected ? TREE_ROW_SELECTED_CLASS : TREE_ROW_CLASS} ${columnsClassName}`
  return (
    <li className={rowClassName} style={rowStyle(depth)}>
      {onSelectFile ? (
        <button
          aria-current={selected ? 'true' : undefined}
          className={TREE_ITEM_CLASS}
          onClick={() => onSelectFile(node.file)}
          onDoubleClick={onActivateFile ? () => onActivateFile(node.file) : undefined}
          onPointerDown={onPrefetchFile && !selected ? (event) => {
            if (event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey) {
              onPrefetchFile(node.file)
            }
          } : undefined}
          title={node.path}
          type="button"
        >
          {label}
        </button>
      ) : (
        <div className="flex min-w-0 items-center gap-1.5">{label}</div>
      )}
      <div className="flex items-center gap-1.5 text-xs leading-4">
        {renderFileMeta?.(node.file)}
      </div>
      {showVisibility && <VisibilityBadge compact visibility={node.file.label} />}
    </li>
  )
}) as <TFile extends FileSystemTreeFileBase>(props: FileRowProps<TFile>) => ReactNode

type FolderRowProps<TFile extends FileSystemTreeFileBase> = {
  folderState: FolderState
  columnsClassName: string
  depth: number
  renderFileMeta?: (file: TFile) => ReactNode
  node: Extract<FileSystemTreeNode<TFile>, { type: 'folder' }>
  onActivateFile?: (file: TFile) => void
  onPrefetchFile?: (file: TFile) => void
  onSelectFile?: (file: TFile) => void
  onToggleFolder: (key: string) => void
  selectedAncestorKeys: ReadonlySet<string>
  selectedPath: string
  showVisibility: boolean
}

const FileSystemTreeFolderRow = memo(function FileSystemTreeFolderRow<TFile extends FileSystemTreeFileBase>({
  folderState,
  columnsClassName,
  depth,
  renderFileMeta,
  node,
  onActivateFile,
  onPrefetchFile,
  onSelectFile,
  onToggleFolder,
  selectedAncestorKeys,
  selectedPath,
  showVisibility,
}: FolderRowProps<TFile>) {
  const isCollapsed = folderIsCollapsed(
    folderState,
    node.key,
    selectedAncestorKeys,
    selectedPath,
  )
  const Icon = isCollapsed ? Folder : FolderOpen

  return (
    <>
      <li className={`${TREE_ROW_CLASS} ${columnsClassName}`} style={rowStyle(depth)}>
        <button
          aria-description={`${node.files.length} ${node.files.length === 1 ? 'file' : 'files'}`}
          aria-expanded={!isCollapsed}
          aria-label={`${isCollapsed ? 'Expand' : 'Collapse'} ${node.name}`}
          className={TREE_FOLDER_ITEM_CLASS}
          onClick={() => onToggleFolder(node.key)}
          title={node.path}
          type="button"
        >
          <Icon className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.7} />
          <span className="truncate">{node.name}</span>
          <span className="ml-auto flex shrink-0 items-center gap-1.5 text-xs tabular-nums text-muted-foreground">
            {node.files.length}
            <ChevronRight aria-hidden className={isCollapsed ? CHEVRON_COLLAPSED_CLASS : CHEVRON_EXPANDED_CLASS} />
          </span>
        </button>
        {showVisibility && <VisibilityBadge compact visibility={folderVisibility(node.files)} />}
      </li>
      {!isCollapsed &&
        node.children.map((child) => (
          <TreeNodeBranch
            columnsClassName={columnsClassName}
            depth={depth + 1}
            folderState={folderState}
            key={child.key}
            node={child}
            onActivateFile={onActivateFile}
            onPrefetchFile={onPrefetchFile}
            onSelectFile={onSelectFile}
            onToggleFolder={onToggleFolder}
            renderFileMeta={renderFileMeta}
            selectedAncestorKeys={selectedAncestorKeys}
            selectedPath={selectedPath}
            showVisibility={showVisibility}
          />
        ))}
    </>
  )
}) as <TFile extends FileSystemTreeFileBase>(props: FolderRowProps<TFile>) => ReactNode

function folderKeys<TFile extends FileSystemTreeFileBase>(node: FileSystemTreeNode<TFile>): string[] {
  return node.type === 'folder'
    ? [node.key, ...node.children.flatMap((child) => folderKeys(child))]
    : []
}

type FolderState = {
  collapsedForSelection: Map<string, string>
  expanded: Set<string>
}

function folderIsCollapsed(
  state: FolderState,
  key: string,
  selectedAncestorKeys: ReadonlySet<string>,
  selectedPath: string,
) {
  if (state.expanded.has(key)) return false
  return !(
    selectedAncestorKeys.has(key) &&
    state.collapsedForSelection.get(key) !== selectedPath
  )
}

function FilePathLabel({ name, path }: { name: string; path: string }) {
  return (
    <>
      <File className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.7} />
      <span className="truncate" title={path}>
        {name}
      </span>
    </>
  )
}
