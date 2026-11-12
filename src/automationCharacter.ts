export function matchesAutomationCharacter(assignment: string | null, character: string | null): boolean {
  return assignment === null || assignment === character;
}
