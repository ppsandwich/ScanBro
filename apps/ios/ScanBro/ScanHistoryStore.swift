import Foundation
import SQLite3

struct HistoryRecord: Identifiable, Hashable {
    let id: Int64
    let payload: String
    let symbology: String
    let tier: String
    let grade: String
    let timestampMs: Int64
}

/// 100% offline SQLite3 persistence for durable textarea buffer survival across restarts
/// and searchable scan session history (zero third-party dependencies).
final class ScanHistoryStore {
    private var db: OpaquePointer?

    init() {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let path = dir.appendingPathComponent("scanbro_offline.sqlite3").path

        if sqlite3_open(path, &db) == SQLITE_OK {
            exec("""
                CREATE TABLE IF NOT EXISTS scan_history (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    payload TEXT NOT NULL,
                    symbology TEXT NOT NULL,
                    tier TEXT NOT NULL,
                    grade TEXT NOT NULL,
                    timestamp_ms INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS active_buffer (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    content TEXT NOT NULL,
                    updated_ms INTEGER NOT NULL
                );
            """)
        }
    }

    deinit {
        if let db = db {
            sqlite3_close(db)
        }
    }

    private func exec(_ sql: String) {
        guard let db = db else { return }
        sqlite3_exec(db, sql, nil, nil, nil)
    }

    func saveActiveBuffer(_ text: String) {
        guard let db = db else { return }
        let sql = "INSERT OR REPLACE INTO active_buffer (id, content, updated_ms) VALUES (1, ?, ?);"
        var stmt: OpaquePointer?
        if sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK {
            sqlite3_bind_text(stmt, 1, (text as NSString).utf8String, -1, nil)
            sqlite3_bind_int64(stmt, 2, Int64(Date().timeIntervalSince1970 * 1000))
            sqlite3_step(stmt)
        }
        sqlite3_finalize(stmt)
    }

    func loadActiveBuffer() -> String {
        guard let db = db else { return "" }
        let sql = "SELECT content FROM active_buffer WHERE id = 1;"
        var stmt: OpaquePointer?
        var result = ""
        if sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK {
            if sqlite3_step(stmt) == SQLITE_ROW, let cstr = sqlite3_column_text(stmt, 0) {
                result = String(cString: cstr)
            }
        }
        sqlite3_finalize(stmt)
        return result
    }

    func recordScan(_ item: DecodedItem, timestampMs: Int64) {
        guard let db = db else { return }
        let sql = "INSERT INTO scan_history (payload, symbology, tier, grade, timestamp_ms) VALUES (?, ?, ?, ?, ?);"
        var stmt: OpaquePointer?
        if sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK {
            sqlite3_bind_text(stmt, 1, (item.payload as NSString).utf8String, -1, nil)
            sqlite3_bind_text(stmt, 2, (item.symbology as NSString).utf8String, -1, nil)
            sqlite3_bind_text(stmt, 3, (item.tier as NSString).utf8String, -1, nil)
            sqlite3_bind_text(stmt, 4, (item.grade as NSString).utf8String, -1, nil)
            sqlite3_bind_int64(stmt, 5, timestampMs)
            sqlite3_step(stmt)
        }
        sqlite3_finalize(stmt)
    }

    func searchHistory(_ query: String, limit: Int = 100) -> [HistoryRecord] {
        guard let db = db else { return [] }
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let sql = trimmed.isEmpty
            ? "SELECT id, payload, symbology, tier, grade, timestamp_ms FROM scan_history ORDER BY timestamp_ms DESC LIMIT ?;"
            : "SELECT id, payload, symbology, tier, grade, timestamp_ms FROM scan_history WHERE payload LIKE ? OR symbology LIKE ? ORDER BY timestamp_ms DESC LIMIT ?;"
        var stmt: OpaquePointer?
        var out: [HistoryRecord] = []

        if sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK {
            if trimmed.isEmpty {
                sqlite3_bind_int(stmt, 1, Int32(limit))
            } else {
                let pattern = "%\(trimmed)%"
                sqlite3_bind_text(stmt, 1, (pattern as NSString).utf8String, -1, nil)
                sqlite3_bind_text(stmt, 2, (pattern as NSString).utf8String, -1, nil)
                sqlite3_bind_int(stmt, 3, Int32(limit))
            }
            while sqlite3_step(stmt) == SQLITE_ROW {
                let id = sqlite3_column_int64(stmt, 0)
                let payload = sqlite3_column_text(stmt, 1).map { String(cString: $0) } ?? ""
                let sym = sqlite3_column_text(stmt, 2).map { String(cString: $0) } ?? ""
                let tier = sqlite3_column_text(stmt, 3).map { String(cString: $0) } ?? ""
                let grade = sqlite3_column_text(stmt, 4).map { String(cString: $0) } ?? ""
                let ts = sqlite3_column_int64(stmt, 5)
                out.append(HistoryRecord(id: id, payload: payload, symbology: sym, tier: tier, grade: grade, timestampMs: ts))
            }
        }
        sqlite3_finalize(stmt)
        return out
    }
}
