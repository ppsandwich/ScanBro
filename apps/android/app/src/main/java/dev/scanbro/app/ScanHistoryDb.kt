package dev.scanbro.app

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper

data class HistoryRecord(
    val id: Long,
    val payload: String,
    val symbology: String,
    val tier: String,
    val grade: String,
    val timestampMs: Long
)

/**
 * 100% offline local SQLite archive for durable textarea buffer survival across restarts
 * and searchable scan session history (PRD Section 7.1 & 7.2).
 */
class ScanHistoryDb(context: Context) :
    SQLiteOpenHelper(context, "scanbro_offline.db", null, 1) {

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS scan_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                payload TEXT NOT NULL,
                symbology TEXT NOT NULL,
                tier TEXT NOT NULL,
                grade TEXT NOT NULL,
                timestamp_ms INTEGER NOT NULL
            )
            """.trimIndent()
        )
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS active_buffer (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                content TEXT NOT NULL,
                updated_ms INTEGER NOT NULL
            )
            """.trimIndent()
        )
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) {}

    fun saveActiveBuffer(text: String) {
        val cv = ContentValues().apply {
            put("id", 1)
            put("content", text)
            put("updated_ms", System.currentTimeMillis())
        }
        writableDatabase.insertWithOnConflict("active_buffer", null, cv, SQLiteDatabase.CONFLICT_REPLACE)
    }

    fun loadActiveBuffer(): String {
        readableDatabase.rawQuery("SELECT content FROM active_buffer WHERE id = 1", null).use { c ->
            return if (c.moveToFirst()) c.getString(0) else ""
        }
    }

    fun recordScan(item: DecodedItem, timestampMs: Long) {
        val cv = ContentValues().apply {
            put("payload", item.payload)
            put("symbology", item.symbology)
            put("tier", item.tier)
            put("grade", item.grade)
            put("timestamp_ms", timestampMs)
        }
        writableDatabase.insert("scan_history", null, cv)
    }

    fun searchHistory(query: String, limit: Int = 100): List<HistoryRecord> {
        val q = query.trim()
        val cursor = if (q.isEmpty()) {
            readableDatabase.rawQuery(
                "SELECT id, payload, symbology, tier, grade, timestamp_ms FROM scan_history ORDER BY timestamp_ms DESC LIMIT ?",
                arrayOf(limit.toString())
            )
        } else {
            val like = "%$q%"
            readableDatabase.rawQuery(
                "SELECT id, payload, symbology, tier, grade, timestamp_ms FROM scan_history WHERE payload LIKE ? OR symbology LIKE ? ORDER BY timestamp_ms DESC LIMIT ?",
                arrayOf(like, like, limit.toString())
            )
        }
        return buildList {
            cursor.use { c ->
                while (c.moveToNext()) {
                    add(
                        HistoryRecord(
                            id = c.getLong(0),
                            payload = c.getString(1),
                            symbology = c.getString(2),
                            tier = c.getString(3),
                            grade = c.getString(4),
                            timestampMs = c.getLong(5)
                        )
                    )
                }
            }
        }
    }

    fun clearHistory() {
        writableDatabase.delete("scan_history", null, null)
    }
}
