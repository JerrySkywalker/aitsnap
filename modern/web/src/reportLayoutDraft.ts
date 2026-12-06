// SPDX-License-Identifier: Apache-2.0

export type ReportLayout = 'inline' | 'table';

export const defaultReportLayout: ReportLayout = 'inline';

export const reportLayoutLabels: Record<ReportLayout, string> = {
  inline: '单列图片',
  table: '两列表格',
};

type PublishLayout = (layout: ReportLayout) => void;

export type ReportLayoutReview = {
  current: ReportLayout;
  accept: (approved: ReportLayout | null) => boolean;
};

export function createReportLayoutDraft() {
  let current = defaultReportLayout;
  let revision = Symbol();

  function invalidate() {
    revision = Symbol();
  }

  function replace(layout: ReportLayout, publish: PublishLayout) {
    invalidate();
    current = layout;
    publish(layout);
  }

  return {
    invalidate,
    replace,
    beginReview(expected: ReportLayout, publish: PublishLayout): ReportLayoutReview {
      invalidate();
      const reviewedRevision = revision;
      return {
        current,
        accept(approved) {
          if (revision !== reviewedRevision || approved !== expected) return false;
          replace(approved, publish);
          return true;
        },
      };
    },
  };
}
