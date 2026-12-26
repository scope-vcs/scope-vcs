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
const TREE_ITEM_CLASS =
  'flex min-w-0 items-center gap-1.5 self-stretch rounded-sm text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring'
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

export const FileSystemTree = memo(FileSystemTreeContent) as typeof FileSystemTreeContent

function FileSystemTreeContent<TFile extends FileSystemTreeFileBase>({
  expandFolders = false,
  files,
  folders,
  renderFileMeta,
  metaColumnLabel = null,
  onActivateFile,
  onSelectFile,
  selectedFilePath = null,
  showVisibility,
}: {
  expandFolders?: boolean
  files: TFile[]
  folders?: FileSystemTreeFolders
  renderFileMeta?: (file: TFile) => ReactNode
  metaColumnLabel?: ReactNode
  onActivateFile?: (file: TFile) => void
  onSelectFile?: (file: TFile) => void
  selectedFilePath?: string | null
  showVisibility: boolean
}) {
  const root = useMemo(() => buildFileSystemTree(files), [files])
  const columnsClassName = treeColumnsClassName(showVisibility)
  const ownFolders = useFileSystemTreeFolders(expandFolders)

  return (
    <FileSystemTreeRows
      columnsClassName={columnsClassName}
      folders={folders ?? ownFolders}
      renderFileMeta={renderFileMeta}
      onActivateFile={onActivateFile}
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
  folders: [folderState, setFolderState],
  renderFileMeta,
  metaColumnLabel,
  onActivateFile,
  onSelectFile,
  root,
  selectedFilePath,
  showVisibility,
}: {
  columnsClassName: string
  folders: FileSystemTreeFolders
  renderFileMeta?: (file: TFile) => ReactNode
  metaColumnLabel: ReactNode
  onActivateFile?: (file: TFile) => void
  onSelectFile?: (file: TFile) => void
  root: Extract<FileSystemTreeNode<TFile>, { type: 'folder' }>
  selectedFilePath: string | null
  showVisibility: boolean
}) {
  const selectedPath = normalizeFilePath(selectedFilePath ?? '')
  const selectedAncestorKeys = useMemo(
    () => new Set(ancestorFolderKeys(selectedPath)),
    [selectedPath],
  )

  function toggleFolder(key: string) {
    setFolderState((current) => {
      const next: FolderState = {
        ...current,
        collapsedForSelection: new Map(current.collapsedForSelection),
        toggled: new Map(current.toggled),
      }
      if (folderIsCollapsed(current, key, selectedAncestorKeys, selectedPath)) {
        next.toggled.set(key, true)
        next.collapsedForSelection.delete(key)
      } else {
        next.toggled.set(key, false)
        if (selectedAncestorKeys.has(key)) {
          next.collapsedForSelection.set(key, selectedPath)
        }
      }
      return next
    })
  }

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
          <FileSystemTreeNodeRow
            folderState={folderState}
            columnsClassName={columnsClassName}
            depth={0}
            renderFileMeta={renderFileMeta}
            key={node.key}
            node={node}
            onActivateFile={onActivateFile}
            onSelectFile={onSelectFile}
            onToggleFolder={toggleFolder}
            selectedAncestorKeys={selectedAncestorKeys}
            selectedFilePath={selectedFilePath}
            showVisibility={showVisibility}
          />
        ))}
      </ul>
      {showVisibility ? <div className="px-3 pt-4 pb-2"><VisibilityLegend /></div> : null}
    </div>
  )
}

function FileSystemTreeNodeRow<TFile extends FileSystemTreeFileBase>({
  folderState,
  columnsClassName,
  depth,
  renderFileMeta,
  node,
  onActivateFile,
  onSelectFile,
  onToggleFolder,
  selectedAncestorKeys,
  selectedFilePath,
  showVisibility,
}: {
  folderState: FolderState
  columnsClassName: string
  depth: number
  renderFileMeta?: (file: TFile) => ReactNode
  node: FileSystemTreeNode<TFile>
  onActivateFile?: (file: TFile) => void
  onSelectFile?: (file: TFile) => void
  onToggleFolder: (key: string) => void
  selectedAncestorKeys: ReadonlySet<string>
  selectedFilePath: string | null
  showVisibility: boolean
}) {
  const indent = depth * 1.25
  const style = { paddingInlineStart: `${0.5 + indent}rem`, minWidth: `${6.75 + indent}rem` }
  if (node.type === 'file') {
    const selected =
      selectedFilePath !== null &&
      normalizeFilePath(selectedFilePath) === normalizeFilePath(node.file.path)
    const label = <FilePathLabel name={node.name} path={node.path} />
    return (
      <li
        className={cn(TREE_ROW_CLASS, columnsClassName, selected && 'bg-accent font-medium hover:bg-accent')}
        style={style}
      >
        {onSelectFile ? (
          <button
            aria-current={selected ? 'true' : undefined}
            className={TREE_ITEM_CLASS}
            onClick={() => onSelectFile(node.file)}
            onDoubleClick={onActivateFile ? () => onActivateFile(node.file) : undefined}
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
  }

  const isCollapsed = folderIsCollapsed(
    folderState,
    node.key,
    selectedAncestorKeys,
    normalizeFilePath(selectedFilePath ?? ''),
  )
  const Icon = isCollapsed ? Folder : FolderOpen

  return (
    <>
      <li className={cn(TREE_ROW_CLASS, columnsClassName)} style={style}>
        <button
          aria-description={`${node.files.length} ${node.files.length === 1 ? 'file' : 'files'}`}
          aria-expanded={!isCollapsed}
          aria-label={`${isCollapsed ? 'Expand' : 'Collapse'} ${node.name}`}
          className={cn(TREE_ITEM_CLASS, 'col-span-2')}
          onClick={() => onToggleFolder(node.key)}
          title={node.path}
          type="button"
        >
          <Icon className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.7} />
          <span className="truncate">{node.name}</span>
          <span className="ml-auto flex shrink-0 items-center gap-1.5 text-xs tabular-nums text-muted-foreground">
            {node.files.length}
            <ChevronRight aria-hidden className={cn('size-3.5 transition-transform', !isCollapsed && 'rotate-90')} />
          </span>
        </button>
        {showVisibility && <VisibilityBadge compact visibility={folderVisibility(node.files)} />}
      </li>
      {!isCollapsed &&
        node.children.map((child) => (
          <FileSystemTreeNodeRow
            folderState={folderState}
            columnsClassName={columnsClassName}
            depth={depth + 1}
            renderFileMeta={renderFileMeta}
            key={child.key}
            node={child}
            onActivateFile={onActivateFile}
            onSelectFile={onSelectFile}
            onToggleFolder={onToggleFolder}
            selectedAncestorKeys={selectedAncestorKeys}
            selectedFilePath={selectedFilePath}
            showVisibility={showVisibility}
          />
        ))}
    </>
  )
}

export type FileSystemTreeFolders = ReturnType<typeof useFileSystemTreeFolders>

export function useFileSystemTreeFolders(expandedByDefault = false) {
  return useState<FolderState>(() => ({ collapsedForSelection: new Map(), expandedByDefault, toggled: new Map() }))
}

type FolderState = {
  collapsedForSelection: Map<string, string>
  expandedByDefault: boolean
  toggled: Map<string, boolean>
}

function folderIsCollapsed(
  state: FolderState,
  key: string,
  selectedAncestorKeys: ReadonlySet<string>,
  selectedPath: string,
) {
  if (state.toggled.get(key) ?? state.expandedByDefault) return false
  return !(
    selectedAncestorKeys.has(key) &&
    state.collapsedForSelection.get(key) !== selectedPath
  )
}

function FilePathLabel({ name, path }: { name: string; path: string }) {
  return (
    <>
      <File className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.7} />
      <span className="truncate" title={normalizeFilePath(path)}>
        {name}
      </span>
    </>
  )
}
