export const skillSets = [
  "Archery", "Brawling", "Cestus", "Chainblade", "Dual Axes", "Dual Daggers",
  "Falcata", "Falx", "Hoplite Combat", "Knives", "Cineran Knife Fighting",
  "One-Handed Axes", "One-Handed Swords", "Avros", "Nelsor", "Pardelian",
  "One-Handed Crushing", "Pankration", "Two-Handed Axes", "Two-Handed Crushing",
  "Sling", "Spears", "Staves", "Tridents", "Whips", "Shields", "Combat Maneuvers",
];

export type SkillStatistic = "hits" | "crits" | "stuns" | "co" | "trips" | "breaks";
export type SuccessComparison = "" | "greaterThanOrEqual" | "lessThanOrEqual";

type StatisticRecord = {
  actionType: string;
  actionName: string;
  outcome: {
    success: number | null;
    hit: boolean | null;
    crit: boolean;
    causedStun: boolean;
    triggeredCo?: boolean | null;
    causedKnockdown: boolean;
    brokeBone: boolean;
  };
};

export type SkillStatisticsRow = {
  name: string;
  attempts: number;
  hitAttempts: number;
  counts: Record<SkillStatistic, number>;
};

export function calculateSkillStatistics(
  records: StatisticRecord[],
  skillSet: string,
  learnedSkills: string[],
  comparison: SuccessComparison,
  successValue: string,
): SkillStatisticsRow[] {
  const prefix = `${skillSet.toLowerCase().replace(/[^a-z0-9]+/g, "_")}.`;
  const rows = new Map<string, SkillStatisticsRow>();
  const skillName = (name: string) => {
    const setPrefix = `${skillSet} `;
    return name.toLowerCase().startsWith(setPrefix.toLowerCase()) ? name.slice(setPrefix.length) : name;
  };
  const newRow = (name: string): SkillStatisticsRow => ({
    name,
    attempts: 0,
    hitAttempts: 0,
    counts: { hits: 0, crits: 0, stuns: 0, co: 0, trips: 0, breaks: 0 },
  });

  for (const record of records) {
    if (!record.actionType.startsWith(prefix)) continue;
    const name = skillName(record.actionName);
    const key = name.toLowerCase();
    let row = rows.get(key);
    if (!row) {
      row = newRow(name);
      rows.set(key, row);
    }
    if (comparison && successValue !== "") {
      const success = record.outcome.success;
      const threshold = Number(successValue);
      if (success === null || !Number.isFinite(threshold)
        || (comparison === "greaterThanOrEqual" && success < threshold)
        || (comparison === "lessThanOrEqual" && success > threshold)) continue;
    }
    row.attempts++;
    if (record.outcome.hit !== null) row.hitAttempts++;
    if (record.outcome.hit === true) row.counts.hits++;
    if (record.outcome.crit) row.counts.crits++;
    if (record.outcome.causedStun) row.counts.stuns++;
    if (record.outcome.triggeredCo) row.counts.co++;
    if (record.outcome.causedKnockdown) row.counts.trips++;
    if (record.outcome.brokeBone) row.counts.breaks++;
  }

  const setPrefix = `${skillSet} `.toLowerCase();
  for (const skill of learnedSkills) {
    if (!skill.toLowerCase().startsWith(setPrefix)) continue;
    const name = skillName(skill);
    if (name.toLowerCase() === "combat") continue;
    const key = name.toLowerCase();
    if (![...rows.keys()].some((existing) => existing.startsWith(key))) rows.set(key, newRow(name));
  }
  return [...rows.values()].sort((a, b) => a.name.localeCompare(b.name));
}
