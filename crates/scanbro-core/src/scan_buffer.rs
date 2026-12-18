//! Default ScanBro Capture Workspace Model: Live One-Scan-Per-Line Textarea with
//! Per-Scan Undo/Redo, One-Tap Copy Formatting, Smart Hold-Deduplication, and Local Exports.

use scanbro_types::{DecodeTier, Symbology};

/// Metadata captured alongside each scanned line for history, inspection, and CSV/JSON export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanEntry {
    pub value: String,
    pub symbology: Option<Symbology>,
    pub tier: Option<DecodeTier>,
    pub timestamp_ms: u64,
}

/// Anti-spam policy preventing continuous video capture from flooding duplicate lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupPolicy {
    /// Default: suppress same value while tracked in frame and for `cooldown_ms` after leaving view.
    /// Scanning a *different* barcode always captures immediately with zero delay.
    HoldLockWithCooldown { cooldown_ms: u64 },
    /// Ignore any barcode value already present in the active textarea buffer.
    UniqueOnly,
    /// Capture one scan and mark the buffer paused until the user resumes scanning.
    PauseAfterEachScan,
}

impl Default for DedupPolicy {
    fn default() -> Self {
        Self::HoldLockWithCooldown { cooldown_ms: 1500 }
    }
}

/// Outcome of submitting a verified decode to `ScanBuffer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendOutcome {
    Appended,
    SuppressedDuplicate,
    SuppressedPaused,
}

#[derive(Debug, Clone)]
enum BufferCommand {
    AppendScan(ScanEntry),
    Clear(Vec<ScanEntry>),
    ManualEdit {
        before: Vec<ScanEntry>,
        after: Vec<ScanEntry>,
    },
}

/// Shared cross-platform state machine backing the large monospace scan textarea on iOS & Android.
#[derive(Debug, Clone)]
pub struct ScanBuffer {
    entries: Vec<ScanEntry>,
    undo_stack: Vec<BufferCommand>,
    redo_stack: Vec<BufferCommand>,
    policy: DedupPolicy,
    paused: bool,
    /// Value currently locked in frame (and timestamp when it was last seen in frame).
    held_value: Option<(String, u64)>,
}

impl Default for ScanBuffer {
    fn default() -> Self {
        Self::new(DedupPolicy::default())
    }
}

impl ScanBuffer {
    pub fn new(policy: DedupPolicy) -> Self {
        Self {
            entries: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            policy,
            paused: false,
            held_value: None,
        }
    }

    pub fn policy(&self) -> DedupPolicy {
        self.policy
    }

    pub fn set_policy(&mut self, policy: DedupPolicy) {
        self.policy = policy;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if !paused {
            // Explicit scan trigger clears hold-lock so intentional re-scans work immediately
            self.held_value = None;
        }
    }

    pub fn scan_count(&self) -> usize {
        self.entries.len()
    }

    pub fn entries(&self) -> &[ScanEntry] {
        &self.entries
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Notify the hold-lock tracker when a frame contains NO matching barcode (or a different one),
    /// allowing cooldown expiry to unlock re-scanning the same item once it leaves view.
    pub fn tick_frame_seen(&mut self, visible_values: &[&str], now_ms: u64) {
        if let Some((held, last_seen)) = &mut self.held_value {
            if visible_values.iter().any(|&v| v == held.as_str()) {
                *last_seen = now_ms;
            }
        }
    }

    /// Explicitly append a scan triggered by Photo Rescue or Tap-to-Pick even while live scanning is paused.
    pub fn append_explicit(
        &mut self,
        value: String,
        symbology: Symbology,
        tier: DecodeTier,
        now_ms: u64,
    ) -> AppendOutcome {
        let was_paused = self.paused;
        self.paused = false;
        let outcome = self.append_scan(value, symbology, tier, now_ms);
        self.paused = was_paused;
        outcome
    }

    /// Append a verified barcode scan according to the active deduplication policy.
    pub fn append_scan(
        &mut self,
        value: String,
        symbology: Symbology,
        tier: DecodeTier,
        now_ms: u64,
    ) -> AppendOutcome {
        if self.paused {
            return AppendOutcome::SuppressedPaused;
        }

        match self.policy {
            DedupPolicy::HoldLockWithCooldown { cooldown_ms } => {
                if let Some((held, last_seen)) = &mut self.held_value {
                    if held == &value && now_ms.saturating_sub(*last_seen) < cooldown_ms {
                        *last_seen = now_ms;
                        return AppendOutcome::SuppressedDuplicate;
                    }
                }
                self.held_value = Some((value.clone(), now_ms));
            }
            DedupPolicy::UniqueOnly => {
                if self.entries.iter().any(|e| e.value == value) {
                    return AppendOutcome::SuppressedDuplicate;
                }
                self.held_value = Some((value.clone(), now_ms));
            }
            DedupPolicy::PauseAfterEachScan => {
                self.paused = true;
                self.held_value = Some((value.clone(), now_ms));
            }
        }

        let entry = ScanEntry {
            value,
            symbology: Some(symbology),
            tier: Some(tier),
            timestamp_ms: now_ms,
        };
        self.entries.push(entry.clone());
        self.undo_stack.push(BufferCommand::AppendScan(entry));
        self.redo_stack.clear();
        AppendOutcome::Appended
    }

    /// Undo exactly one scan (or reverse the most recent Clear / manual edit).
    pub fn undo(&mut self) -> bool {
        let Some(cmd) = self.undo_stack.pop() else {
            return false;
        };
        match cmd {
            BufferCommand::AppendScan(entry) => {
                self.entries.pop();
                self.redo_stack.push(BufferCommand::AppendScan(entry));
            }
            BufferCommand::Clear(prev) => {
                self.entries = prev.clone();
                self.redo_stack.push(BufferCommand::Clear(prev));
            }
            BufferCommand::ManualEdit { before, after } => {
                self.entries = before.clone();
                self.redo_stack.push(BufferCommand::ManualEdit { before, after });
            }
        }
        true
    }

    /// Redo exactly one previously undone scan (or re-apply Clear / manual edit).
    pub fn redo(&mut self) -> bool {
        let Some(cmd) = self.redo_stack.pop() else {
            return false;
        };
        match cmd {
            BufferCommand::AppendScan(entry) => {
                self.entries.push(entry.clone());
                self.undo_stack.push(BufferCommand::AppendScan(entry));
            }
            BufferCommand::Clear(prev) => {
                self.entries.clear();
                self.undo_stack.push(BufferCommand::Clear(prev));
            }
            BufferCommand::ManualEdit { before, after } => {
                self.entries = after.clone();
                self.undo_stack.push(BufferCommand::ManualEdit { before, after });
            }
        }
        true
    }

    /// Clear all lines as a single undoable operation.
    pub fn clear(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let prev = core::mem::take(&mut self.entries);
        self.undo_stack.push(BufferCommand::Clear(prev));
        self.redo_stack.clear();
        self.held_value = None;
    }

    /// Record a direct manual edit inside the textarea on the same Undo/Redo stack.
    pub fn apply_manual_edit(&mut self, new_text: &str, now_ms: u64) {
        let before = self.entries.clone();
        let after: Vec<ScanEntry> = new_text
            .lines()
            .filter(|l| !l.is_empty())
            .map(|line| {
                // Preserve metadata if an existing entry matches this line
                if let Some(existing) = before.iter().find(|e| e.value == line) {
                    existing.clone()
                } else {
                    ScanEntry {
                        value: line.to_string(),
                        symbology: None,
                        tier: None,
                        timestamp_ms: now_ms,
                    }
                }
            })
            .collect();

        if before == after {
            return;
        }
        self.entries = after.clone();
        self.undo_stack.push(BufferCommand::ManualEdit { before, after });
        self.redo_stack.clear();
    }

    /// Full textarea display text (`one scan per line`, newline-terminated when non-empty).
    pub fn textarea_text(&self) -> String {
        if self.entries.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        for e in &self.entries {
            out.push_str(&e.value);
            out.push('\n');
        }
        out
    }

    /// Exact clipboard payload for one-tap Copy (newline-separated, trimmed of trailing blank lines).
    pub fn copy_text(&self) -> String {
        let mut out = String::new();
        for (i, e) in self.entries.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&e.value);
        }
        out
    }

    /// Export scans as RFC-4180 CSV (`value,symbology,tier,timestamp_ms`).
    pub fn export_csv(&self) -> String {
        let mut out = String::from("value,symbology,tier,timestamp_ms\n");
        for e in &self.entries {
            let escaped = e.value.replace('"', "\"\"");
            let sym = e.symbology.map(|s| s.name()).unwrap_or("manual");
            let tier = e.tier.map(|t| t.label()).unwrap_or("manual");
            out.push_str(&format!("\"{escaped}\",\"{sym}\",\"{tier}\",{}\n", e.timestamp_ms));
        }
        out
    }

    /// Export scans as offline JSON array.
    pub fn export_json(&self) -> String {
        let mut out = String::from("[\n");
        for (i, e) in self.entries.iter().enumerate() {
            let escaped = e
                .value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n");
            let sym = e.symbology.map(|s| s.name()).unwrap_or("manual");
            let tier = e.tier.map(|t| t.label()).unwrap_or("manual");
            let comma = if i + 1 < self.entries.len() { "," } else { "" };
            out.push_str(&format!(
                "  {{\"value\":\"{escaped}\",\"symbology\":\"{sym}\",\"tier\":\"{tier}\",\"timestamp_ms\":{}}}{comma}\n",
                e.timestamp_ms
            ));
        }
        out.push(']');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_scan_per_line_undo_redo_clear_and_copy() {
        let mut buf = ScanBuffer::default();
        assert_eq!(
            buf.append_scan("4006381333931".into(), Symbology::Ean13, DecodeTier::Tier1E2e, 100),
            AppendOutcome::Appended
        );
        // Same value held within 1500ms cooldown is suppressed
        assert_eq!(
            buf.append_scan("4006381333931".into(), Symbology::Ean13, DecodeTier::Tier1E2e, 500),
            AppendOutcome::SuppressedDuplicate
        );
        // Different barcode captures immediately with zero delay
        assert_eq!(
            buf.append_scan("SCANBRO-01".into(), Symbology::Code128, DecodeTier::Tier1E2e, 550),
            AppendOutcome::Appended
        );
        assert_eq!(buf.copy_text(), "4006381333931\nSCANBRO-01");

        // Undo removes exactly one scan
        assert!(buf.undo());
        assert_eq!(buf.copy_text(), "4006381333931");
        assert!(buf.can_redo());

        // Redo restores exactly one scan
        assert!(buf.redo());
        assert_eq!(buf.copy_text(), "4006381333931\nSCANBRO-01");

        // Clear is single-operation undoable
        buf.clear();
        assert_eq!(buf.scan_count(), 0);
        assert!(buf.undo());
        assert_eq!(buf.scan_count(), 2);
        assert_eq!(buf.copy_text(), "4006381333931\nSCANBRO-01");
    }
}
