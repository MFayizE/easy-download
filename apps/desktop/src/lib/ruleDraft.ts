import type { RoutingRuleDto } from "./types";

const BYTES_PER_MB = 1_000_000;
const ANY_NAME = "{name}.{ext}";

/** A routing rule as the form shows it: an empty field asks for nothing. */
export interface RuleDraft {
  id: string | null;
  name: string;
  enabled: boolean;
  domain: string;
  extension: string;
  mime: string;
  urlRegex: string;
  minMb: number | null;
  maxMb: number | null;
  folder: string;
  filename: string;
  category: string;
  priorityMode: RoutingRuleDto["priorityMode"];
}

export const emptyDraft = (): RuleDraft => ({
  id: null,
  name: "",
  enabled: true,
  domain: "",
  extension: "",
  mime: "",
  urlRegex: "",
  minMb: null,
  maxMb: null,
  folder: "",
  filename: ANY_NAME,
  category: "General",
  priorityMode: "NormalSegmented",
});

const toMb = (bytes: number | null) => (bytes === null ? null : bytes / BYTES_PER_MB);

export const draftOf = (rule: RoutingRuleDto): RuleDraft => ({
  id: rule.id,
  name: rule.name,
  enabled: rule.enabled,
  domain: rule.matchDomainGlob ?? "",
  extension: rule.matchExtGlob ?? "",
  mime: rule.matchMimeGlob ?? "",
  urlRegex: rule.matchUrlRegex ?? "",
  minMb: toMb(rule.minSizeBytes),
  maxMb: toMb(rule.maxSizeBytes),
  folder: rule.targetDir,
  filename: rule.filenameTemplate,
  category: rule.category,
  priorityMode: rule.priorityMode,
});

// A number field that was emptied gives `null`, or `undefined` in some browsers.
const toBytes = (mb: number | null | undefined) =>
  mb === null || mb === undefined ? null : Math.round(mb * BYTES_PER_MB);

export function ruleOf(draft: RuleDraft, priority: number): RoutingRuleDto {
  return {
    id: draft.id,
    priority,
    enabled: draft.enabled,
    name: draft.name.trim(),
    matchDomainGlob: draft.domain.trim() || null,
    matchMimeGlob: draft.mime.trim() || null,
    // People write ".iso" as well.
    matchExtGlob: draft.extension.trim().replace(/^\*?\./, "") || null,
    matchUrlRegex: draft.urlRegex.trim() || null,
    minSizeBytes: toBytes(draft.minMb),
    maxSizeBytes: toBytes(draft.maxMb),
    targetDir: draft.folder.trim(),
    filenameTemplate: draft.filename.trim() || ANY_NAME,
    category: draft.category.trim() || "General",
    priorityMode: draft.priorityMode,
  };
}

/** What a rule applies to, in a few words. */
export function conditionsOf(rule: RoutingRuleDto): string {
  const { minSizeBytes: min, maxSizeBytes: max } = rule;
  const parts = [
    rule.matchExtGlob && `.${rule.matchExtGlob} files`,
    rule.matchDomainGlob && `from ${rule.matchDomainGlob}`,
    rule.matchMimeGlob && `of type ${rule.matchMimeGlob}`,
    rule.matchUrlRegex && `with ${rule.matchUrlRegex} in the link`,
    min !== null && `from ${toMb(min)} MB`,
    max !== null && `up to ${toMb(max)} MB`,
  ].filter(Boolean);
  return parts.length > 0 ? parts.join(", ") : "Every download";
}
