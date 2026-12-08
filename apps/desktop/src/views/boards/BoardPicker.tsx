import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Icon, IconButton, Popover } from "../../ui";
import { useStrings } from "../../useStrings";
import type { ProfileRecord } from "../../types";
import styles from "./BoardPicker.module.css";
import { strings } from "./strings";

export interface BoardPickerProps {
  boards: ProfileRecord[];
  current: ProfileRecord | null;
  onSelect(id: string): void;
  onNew(): void;
  onEdit(id: string): void;
  onImport(): void;
  onExport(id: string): void;
}

const SEARCH_FROM = 7;

export function BoardPicker({ boards, current, onSelect, onNew, onEdit, onImport, onExport }: BoardPickerProps) {
  const s = useStrings(strings);
  const name = current?.profile.name || "";
  return (
    <Popover
      trigger={(p) => (
        <button
          type="button"
          className={styles.trigger}
          aria-haspopup="dialog"
          aria-label={current ? `${s.boardsLabel}: ${name} ${current.profile.revision}`.trim() : s.choose}
          title={current ? name : undefined}
          {...p}
        >
          {current ? (
            <>
              <span className={styles.triggerName}>{name}</span>
              {current.profile.revision && <span className={styles.triggerRev}>{current.profile.revision}</span>}
            </>
          ) : (
            <span className={styles.triggerName}>{s.choose}</span>
          )}
          <Icon name="chevron-down" size={16} className={styles.chevron} />
        </button>
      )}
    >
      {(close) => (
        <PickerList
          boards={boards}
          current={current}
          close={close}
          onSelect={onSelect}
          onNew={onNew}
          onEdit={onEdit}
          onImport={onImport}
          onExport={onExport}
        />
      )}
    </Popover>
  );
}

function refStatus(rec: ProfileRecord, s: typeof strings.en): string {
  const f = !!rec.golden_front_file;
  const b = !!rec.golden_back_file;
  return f && b ? s.refBoth : f ? s.refFront : b ? s.refBack : s.refNone;
}

interface ListProps extends BoardPickerProps {
  close: () => void;
}

function PickerList({ boards, current, close, onSelect, onNew, onEdit, onImport, onExport }: ListProps) {
  const s = useStrings(strings);
  const root = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState("");
  const searchable = boards.length >= SEARCH_FROM;

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return boards;
    return boards.filter((b) => `${b.profile.name} ${b.profile.revision}`.toLowerCase().includes(q));
  }, [boards, query]);

  const navItems = () => Array.from(root.current?.querySelectorAll<HTMLElement>("[data-nav]") ?? []);

  useEffect(() => {
    const el = root.current;
    if (!el) return;
    const target =
      el.querySelector<HTMLElement>("input[data-nav]") ??
      el.querySelector<HTMLElement>('[data-current="true"] [data-nav]') ??
      el.querySelector<HTMLElement>("[data-nav]");
    target?.focus();
    // Bring the current board into view in a long list.
    el.querySelector('[data-current="true"]')?.scrollIntoView({ block: "nearest" });
  }, []);

  const pick = (id: string) => {
    close();
    onSelect(id);
  };

  const onKey = (e: KeyboardEvent) => {
    const items = navItems();
    const i = items.indexOf(document.activeElement as HTMLElement);
    const go = (n: number) => {
      e.preventDefault();
      items[(n + items.length) % items.length]?.focus();
    };
    switch (e.key) {
      case "ArrowDown":
        go(i + 1);
        break;
      case "ArrowUp":
        go(i < 0 ? items.length - 1 : i - 1);
        break;
      case "Home":
        if (!(e.target instanceof HTMLInputElement)) go(0);
        break;
      case "End":
        if (!(e.target instanceof HTMLInputElement)) go(items.length - 1);
        break;
      case "ArrowRight": {
        const edit = (e.target as HTMLElement).closest("[data-row]")?.querySelector<HTMLElement>("[data-edit]");
        if (edit && e.target !== edit) {
          e.preventDefault();
          edit.focus();
        }
        break;
      }
      case "ArrowLeft": {
        const row = (e.target as HTMLElement).closest("[data-row]");
        if (row && (e.target as HTMLElement).hasAttribute("data-edit")) {
          e.preventDefault();
          row.querySelector<HTMLElement>("[data-nav]")?.focus();
        }
        break;
      }
      case "Enter":
        if (e.target instanceof HTMLInputElement && shown[0]) {
          e.preventDefault();
          pick(shown[0].profile.id);
        }
        break;
      case "Tab":
        close();
        break;
    }
  };

  return (
    <div ref={root} className={styles.panel} onKeyDown={onKey}>
      {searchable && (
        <div className={styles.searchRow}>
          <Icon name="search" size={16} className={styles.searchIcon} />
          <input
            data-nav
            type="text"
            className={styles.search}
            placeholder={s.search}
            aria-label={s.searchBoards}
            autoComplete="off"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
      )}
      <div className={styles.list} role="group" aria-label={s.boardsLabel}>
        {shown.length === 0 && <p className={styles.empty}>{boards.length === 0 ? s.noBoards : s.noMatches}</p>}
        {shown.map((b) => {
          const isCurrent = b.profile.id === current?.profile.id;
          return (
            <div key={b.profile.id} className={styles.row} data-row data-current={isCurrent}>
              <button
                type="button"
                data-nav
                className={styles.pick}
                aria-current={isCurrent ? "true" : undefined}
                title={b.profile.name}
                onClick={() => pick(b.profile.id)}
              >
                <span className={styles.check}>{isCurrent && <Icon name="check" size={16} />}</span>
                <span className={styles.text}>
                  <span className={styles.name}>{b.profile.name}</span>
                  <span className={styles.meta}>
                    {b.profile.revision ? `${b.profile.revision} · ` : ""}
                    {refStatus(b, s)}
                  </span>
                </span>
              </button>
              <IconButton
                data-edit
                className={styles.edit}
                icon="edit"
                size="sm"
                label={s.editBoard(b.profile.name)}
                onClick={() => {
                  close();
                  onEdit(b.profile.id);
                }}
              />
            </div>
          );
        })}
      </div>
      <div className={styles.actions}>
        <button
          type="button"
          data-nav
          className={styles.action}
          onClick={() => {
            close();
            onNew();
          }}
        >
          <Icon name="plus" size={16} />
          <span className={styles.actionText}>{s.newBoard}</span>
        </button>
        <button
          type="button"
          data-nav
          className={styles.action}
          onClick={() => {
            close();
            onImport();
          }}
        >
          <Icon name="download" size={16} />
          <span className={styles.actionText}>{s.importBoard}</span>
        </button>
        {current && (
          <button
            type="button"
            data-nav
            className={styles.action}
            title={s.exportBoardLabel(current.profile.name)}
            onClick={() => {
              close();
              onExport(current.profile.id);
            }}
          >
            <Icon name="upload" size={16} />
            <span className={styles.actionText}>
              <span>{s.exportBoard}</span>
              <span className={styles.actionName}>{current.profile.name}</span>
              <span>…</span>
            </span>
          </button>
        )}
      </div>
    </div>
  );
}
