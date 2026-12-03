// SPDX-License-Identifier: Apache-2.0

import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import type { CaptureRect } from './LiveCapturePreview';
import type { LegacyShortcut } from './legacyShortcutDraft';
import { reportLayoutLabels, type ReportLayout, type ReportLayoutReview } from './reportLayoutDraft';

type Source = {archive: string; sha256: string; schemaVersion: number};
export type {Source as LegacySettingsSource};
type ExportFormat = "png" | "jpeg" | "bmp";
const exportNameIssue = {
  missingTemplate: '归档中没有文件名模板，另存为会建议默认名称。',
  captureContextRequired: '模板需要原捕获时的结构化上下文。已验证的旧原图可在另存为中建议历史文件名，其他情况使用显示的默认名称。',
  unsupportedTemplate: '模板格式超出可直接使用的范围，另存为会建议默认名称。',
};
type Region = {name: string; enabled: boolean; rect: CaptureRect};
type Profile = {index: number; name: string; regions: Region[]};
type PreferenceChange<T> = {before: T; after: T; beforeSource: Source | null; afterSource: Source};
type Rollback = {startup: PreferenceChange<boolean> | null; previewRate: PreferenceChange<number> | null};
type RollbackReview = {revision: string; rollback: Rollback | null};
const describeContextField = {
  missing: '归档中没有此字段',
  empty: '归档值为空',
  ready: '可读取',
  unsupported: '值无法转换',
  tooLong: '超出草稿长度限制',
};
type ContextField = {name: string; state: keyof typeof describeContextField};
type Review = {
  archived: {
    source: Source;
    activeProfileIndex: number;
    startInTray: boolean | null;
    previewFps: number | null;
    colorMode: 'light' | 'dark' | null;
    shortcuts: LegacyShortcut[];
    captureContext: {text: string | null; fields: ContextField[]};
    wordReportLayout: ReportLayout | null;
    wordReportAutomaticName: boolean;
    originalExport: {format: ExportFormat; suggestedName: string; nameIssue: keyof typeof exportNameIssue | null} | null;
    profiles: Profile[];
    archivedOnly: string[];
  };
  target: {revision: string; startInTray: boolean; previewFps: number};
  layoutEpoch: number | null;
  profileIssues: (string | null)[];
};

const legacyRouteLabels = {save:'保存',copy:'复制',save_and_copy:'保存并复制'};
const describeStartup = (enabled: boolean) => enabled ? '进入通知区域' : '显示工作台';

export function LegacySettingsMigration({
  disabled, beginContextReview, beginReportLayoutReview, onPreferencesApplied, onProfileSaved,
  canExportOriginal, onExportOriginal, onSuggestWordName, onTheme, onShortcutDraft,
}: {
  disabled: boolean;
  beginContextReview: () => (text: string) => boolean;
  beginReportLayoutReview: (expected: ReportLayout) => ReportLayoutReview;
  onPreferencesApplied: (revision: string, startup: boolean | undefined) => Promise<void>;
  onProfileSaved: (cueId?: string) => void;
  canExportOriginal: boolean;
  onExportOriginal: (source: Source, format: ExportFormat) => void;
  onSuggestWordName: (source: Source) => void;
  onTheme: (choice: 'light' | 'dark') => boolean;
  onShortcutDraft: (source: LegacyShortcut[]) => void;
}) {
  const [sources, setSources] = useState<Source[] | null>(null);
  const [selected, setSelected] = useState('');
  const [review, setReview] = useState<Review | null>(null);
  const [rollbackReview, setRollbackReview] = useState<RollbackReview | null>(null);
  const [profileIndex, setProfileIndex] = useState('');
  const [startup, setStartup] = useState(false);
  const [previewRate, setPreviewRate] = useState(false);
  const [working, setWorking] = useState(false);
  const [notice, setNotice] = useState('');
  const busy = disabled || working;
  const source = sources?.find(item => item.archive === selected);
  const profile = review?.archived.profiles.find(item => String(item.index) === profileIndex);
  const issue = profile && review?.profileIssues[profile.index];
  const reviewedSource = review?.archived.source;
  const exactReview = source && reviewedSource && source.archive === reviewedSource.archive &&
    source.sha256 === reviewedSource.sha256 && source.schemaVersion === reviewedSource.schemaVersion;
  const exportNaming = exactReview ? review?.archived.originalExport : null;

  const run = async (action: () => Promise<void>) => {
    setWorking(true);
    setNotice('');
    try {
      await action();
    } catch (error) {
      setNotice(typeof error === 'string' ? error : '旧设置迁移无法完成。');
    } finally {
      setWorking(false);
    }
  };

  const list = () => void run(async () => {
    setReview(null);
    setSelected('');
    setSources(await invoke<Source[]>('legacy_settings_sources'));
  });

  const preview = () => void run(async () => {
    if (!source) return;
    setReview(null);
    setProfileIndex('');
    setStartup(false);
    setPreviewRate(false);
    const next = await invoke<Review>('preview_legacy_settings', {source});
    setReview(next);
    setProfileIndex(String(next.archived.activeProfileIndex));
  });

  const apply = () => void run(async () => {
    if (!review) return;
    const revision = await invoke<string | null>('apply_legacy_preferences', {
      source: review.archived.source, revision: review.target.revision, choice: {startup, previewRate},
    });
    if (revision === null) {
      setNotice('已取消迁移。');
      return;
    }
    setReview(null);
    setStartup(false);
    setPreviewRate(false);
    setRollbackReview(null);
    setNotice('已迁移所选偏好。');
    await onPreferencesApplied(revision, startup ? review.archived.startInTray ?? undefined : undefined);
  });

  const fillContext = () => void run(async () => {
    if (!review?.archived.captureContext.text) return;
    const replaceReviewedDraft = beginContextReview();
    const reviewedDraft = review.archived.captureContext.text;
    const approved = await invoke<string | null>('review_legacy_capture_context', {
      source: review.archived.source, expectedDraft: reviewedDraft,
    });
    if (approved === null) {
      setNotice('已取消填入截图上下文。');
      return;
    }
    if (approved !== reviewedDraft) {
      setNotice('截图上下文预览已更新。请重新核对归档。');
      return;
    }
    setNotice(replaceReviewedDraft(approved)
      ? '已填入截图上下文草稿。'
      : '核对期间已编辑当前草稿。请重新确认。');
  });

  const fillReportLayout = () => void run(async () => {
    const layout = review?.archived.wordReportLayout;
    if (!review || !layout) return;
    const reviewed = beginReportLayoutReview(layout);
    const approved = await invoke<ReportLayout | null>('review_legacy_report_layout', {
      source: review.archived.source, expectedLayout: layout, currentLayout: reviewed.current,
    });
    if (approved === null) {
      setNotice('已取消填入报告排版。');
    } else if (approved !== layout) {
      setNotice('报告排版预览已更新。请重新核对归档。');
    } else {
      setNotice(reviewed.accept(approved)
        ? '已填入 Word 报告的排版草稿。'
        : '核对期间已修改排版或提交报告。请重新确认。');
    }
  });

  const previewRollback = () => void run(async () => {
    setRollbackReview(await invoke<RollbackReview>('preview_legacy_rollback'));
  });

  const rollback = () => void run(async () => {
    if (!rollbackReview?.rollback) return;
    const result = await invoke<{revision: string; startup: boolean | null} | null>('rollback_legacy_preferences', {
      revision: rollbackReview.revision,
    });
    if (!result) {
      setNotice('已取消撤回。');
      return;
    }
    setReview(null);
    setRollbackReview(null);
    setNotice('已撤回上次迁移。');
    await onPreferencesApplied(result.revision, result.startup ?? undefined);
  });

  const saveProfile = () => void run(async () => {
    if (!review || !profile || review.layoutEpoch === null || issue) return;
    const saved = await invoke<{id: string; name: string} | null>('save_legacy_capture_profile', {
      source: review.archived.source, index: profile.index, layoutEpoch: review.layoutEpoch,
    });
    if (!saved) {
      setNotice('已取消迁移。');
      return;
    }
    const wasActive = profile.index === review.archived.activeProfileIndex;
    onProfileSaved(wasActive ? saved.id : undefined);
    setNotice(wasActive
      ? '已保存旧版活动配置的新版本「' + saved.name + '」。可在多区域采集中手动选择并载入。'
      : '已保存新配置「' + saved.name + '」。可在多区域采集内选择载入。');
  });

  return <details className="legacy-settings">
    <summary>迁移已归档的旧设置</summary>
    <button type="button" disabled={busy} onClick={list}>查找工作区内的旧设置</button>
    {sources?.length === 0 && <p>本工作区没有旧设置归档。先用配套的旧工作区迁移工具导入明确选定的文件。</p>}
    {!!sources?.length && <>
      <label>旧设置归档<select value={selected} disabled={busy} onChange={event => {
        setSelected(event.target.value);
        setReview(null);
      }}>
        <option value="">选择一个归档</option>
        {sources.map(item => <option key={item.archive} value={item.archive}>
          {item.archive} · schema {item.schemaVersion} · {item.sha256.slice(0, 12)}
        </option>)}
      </select></label>
      <button type="button" disabled={busy || !source} onClick={preview}>预览旧设置转换</button>
    </>}
    {review && <>
      <p>来源 SHA-256 <code>{review.archived.source.sha256}</code></p>
      <fieldset disabled={busy}>
        <legend>可应用的偏好</legend>
        {review.archived.startInTray !== null && <label className="check">
          <input type="checkbox" checked={startup} onChange={event => setStartup(event.target.checked)}/>
          启动显示 · {describeStartup(review.target.startInTray)} → {describeStartup(review.archived.startInTray)}
        </label>}
        {review.archived.previewFps !== null && <label className="check">
          <input type="checkbox" checked={previewRate} onChange={event => setPreviewRate(event.target.checked)}/>
          手动实时预览默认速度 · {review.target.previewFps} → {review.archived.previewFps} 帧/秒
        </label>}
        {review.archived.startInTray === null && review.archived.previewFps === null &&
          <p>此归档没有可直接应用的启动或预览速度设置。</p>}
        <button type="button" disabled={!startup && !previewRate} onClick={apply}>应用所选偏好</button>
      </fieldset>
      {exactReview && review.archived.colorMode && <fieldset disabled={busy}>
        <legend>旧界面主题</legend>
        <button type="button" onClick={() => {
          if (review.archived.colorMode && onTheme(review.archived.colorMode)) setNotice('已保存旧版主题偏好。');
        }}>应用旧版{review.archived.colorMode==='light'?'浅色':'深色'}主题</button>
      </fieldset>}
      {exactReview && review.archived.shortcuts.length>0 && <fieldset disabled={busy}>
        <legend>旧热键</legend>
        <ul>{review.archived.shortcuts.map(group=><li key={group.route}>
          {legacyRouteLabels[group.route]} · {group.primary??'无主键'} / {group.alternate??'无备用键'}
          {group.wasEnabled!==null&&' · 旧版'+(group.wasEnabled?'启用':'停用')}
        </li>)}</ul>
        <button type="button" onClick={() => {
          onShortcutDraft(review.archived.shortcuts);
          setNotice('已将旧热键填入热键和托盘中的停用草稿。');
        }}>将旧热键填入停用草稿</button>
      </fieldset>}
      <fieldset disabled={busy}>
        <legend>截图上下文草稿</legend>
        <ul>
          {review.archived.captureContext.fields.map(field => <li key={field.name}>
            <code>{field.name}</code> · {describeContextField[field.state]}
          </li>)}
        </ul>
        {review.archived.captureContext.text ? <>
          <p><code>{review.archived.captureContext.text}</code></p>
          <button type="button" onClick={fillContext}>填入截图上下文草稿</button>
        </> : <p>此归档没有可填入的完整上下文草稿。</p>}
      </fieldset>
      {review.archived.wordReportLayout && <fieldset disabled={busy}>
        <legend>Word 报告排版草稿</legend>
        <p>{reportLayoutLabels[review.archived.wordReportLayout]}</p>
        <button type="button" onClick={fillReportLayout}>填入报告排版草稿</button>
      </fieldset>}
      {exactReview && reviewedSource && review.archived.wordReportAutomaticName && <fieldset disabled={busy}>
        <legend>Word 报告文件名建议</legend>
        <p>按本机当前时间建议旧版格式的文件名。保存位置由您在系统对话框中选择。</p>
        <button type="button" onClick={() => onSuggestWordName(reviewedSource)}>将文件名建议带到报告草稿</button>
      </fieldset>}
      {exportNaming && reviewedSource && <fieldset disabled={busy || !canExportOriginal}>
        <legend>原图副本的归档导出建议</legend>
        <p>{exportNaming.format.toUpperCase()} · <code>{exportNaming.suggestedName}</code></p>
        {exportNaming.nameIssue && <p>{exportNameIssue[exportNaming.nameIssue]}</p>}
        <button type="button" onClick={() => onExportOriginal(reviewedSource, exportNaming.format)}>
          按归档建议另存所选原图
        </button>
      </fieldset>}
      <label>旧采集配置<select value={profileIndex} disabled={busy} onChange={event => setProfileIndex(event.target.value)}>
        <option value="">选择一个配置</option>
        {review.archived.profiles.map(item => <option key={item.index} value={item.index}>
          {item.name}{item.index === review.archived.activeProfileIndex ? ' · 旧版活动配置' : ''}
        </option>)}
      </select></label>
      {profile && <>
        {issue ? <p role="status">{issue}</p> : <p>归档的显示器标识与物理边界和当前布局一致。</p>}
        {!!profile.regions.length && <ul>{profile.regions.map(item => <li key={item.name}>
          {item.name} · {item.enabled ? '启用' : '禁用'} · ({item.rect.x}, {item.rect.y}) · {item.rect.width} × {item.rect.height}
        </li>)}</ul>}
        <button type="button" disabled={busy || !!issue || review.layoutEpoch === null} onClick={saveProfile}>
          保存为新的采集配置
        </button>
      </>}
      {!!review.archived.archivedOnly.length && <details>
        <summary>仅保留在归档中的字段</summary>
        <p>{review.archived.archivedOnly.join('、')}</p>
      </details>}
    </>}
    <button type="button" disabled={busy} onClick={previewRollback}>核对上次设置迁移</button>
    {rollbackReview && (
      rollbackReview.rollback ? <fieldset disabled={busy}>
        <legend>撤回上次设置迁移</legend>
        {rollbackReview.rollback.startup && <p>
          启动显示 · {describeStartup(rollbackReview.rollback.startup.after)} → {describeStartup(rollbackReview.rollback.startup.before)}
          {rollbackReview.rollback.startup.beforeSource && <> · 旧来源 {rollbackReview.rollback.startup.beforeSource.sha256.slice(0, 12)}</>}
        </p>}
        {rollbackReview.rollback.previewRate && <p>
          手动实时预览默认速度 · {rollbackReview.rollback.previewRate.after} → {rollbackReview.rollback.previewRate.before} 帧/秒
          {rollbackReview.rollback.previewRate.beforeSource && <> · 旧来源 {rollbackReview.rollback.previewRate.beforeSource.sha256.slice(0, 12)}</>}
        </p>}
        <button type="button" onClick={rollback}>撤回上次迁移</button>
      </fieldset> : <p>没有可撤回的设置迁移。</p>
    )}
    {notice && <p role="status">{notice}</p>}
  </details>;
}
