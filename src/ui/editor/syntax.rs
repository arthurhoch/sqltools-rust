use crate::script::{self, TokenKind};
use crate::ui::theme::SQL_BOLD;
use eframe::egui::{Color32, FontFamily, FontId, Stroke, text::TextFormat};

// The 2.0 worksheet uses a 16-pixel line for 9 pt Courier New at 96 dpi.
// Keep the ruler, folded lines and rectangular selections on the same grid.
pub(super) fn line_height(size: f32) -> f32 {
    size * 4.0 / 3.0
}

pub(super) fn format(kind: TokenKind, word: &str, size: f32, dark: bool) -> TextFormat {
    if dark {
        dark_format(kind, word, size)
    } else {
        classic_format(kind, word, size)
    }
}

fn dark_format(kind: TokenKind, word: &str, size: f32) -> TextFormat {
    let keyword = kind == TokenKind::Word && script::is_keyword(word);
    let color = match kind {
        TokenKind::Comment => Color32::from_rgb(139, 173, 150),
        TokenKind::Literal => Color32::from_rgb(233, 152, 137),
        TokenKind::Identifier => Color32::from_rgb(226, 198, 127),
        TokenKind::Bind => Color32::from_rgb(218, 165, 239),
        TokenKind::Word if keyword => Color32::from_rgb(136, 180, 252),
        TokenKind::Word if word.as_bytes().first().is_some_and(u8::is_ascii_digit) => {
            Color32::from_rgb(139, 173, 150)
        }
        _ => Color32::from_rgb(217, 222, 232),
    };
    let mut format = TextFormat::simple(FontId::monospace(size), color);
    if keyword
        && !matches!(
            word.to_ascii_uppercase().as_str(),
            "BEGIN" | "DECLARE" | "END" | "EXCEPTION" | "IF" | "THEN" | "ELSE" | "ELSIF" | "LOOP"
        )
    {
        format.underline = Stroke::new(1.0, color);
    }
    format
}

fn classic_format(kind: TokenKind, word: &str, size: f32) -> TextFormat {
    let mut font = FontId::monospace(size);
    let navy = Color32::from_rgb(0, 0, 128);
    let green = Color32::from_rgb(0, 128, 0);
    let mut underline = false;
    let mut bold = false;
    let color = match kind {
        TokenKind::Comment => Color32::from_gray(128),
        TokenKind::Literal => green,
        TokenKind::Bind => {
            bold = true;
            Color32::RED
        }
        TokenKind::Word if word.as_bytes().first().is_some_and(u8::is_ascii_digit) => {
            bold = true;
            green
        }
        TokenKind::Word => match group(&word.to_ascii_uppercase()) {
            Group::Keyword => {
                underline = true;
                navy
            }
            Group::Function => {
                underline = true;
                Color32::BLUE
            }
            Group::PlSql => navy,
            Group::Package => Color32::from_rgb(128, 0, 128),
            Group::Other => {
                bold = true;
                Color32::from_rgb(0, 0, 192)
            }
            Group::Plain => Color32::BLACK,
        },
        TokenKind::Symbol if "!%()*+,-./:;<=>@^|~".contains(word) => Color32::BLUE,
        _ => Color32::BLACK,
    };
    if bold {
        font.family = FontFamily::Name(SQL_BOLD.into());
    }
    let mut format = TextFormat::simple(font, color);
    if underline {
        format.underline = Stroke::new(1.0, color);
    }
    format
}

// Editor colours follow the PL/SQL groups in SQLTools 2.0 build 41,
// Settings/languages.xml. Keep the Rust additions for joins and DML.
// Highlighting is independent of SQL parsing and identifier quoting.
#[derive(Clone, Copy)]
enum Group {
    Keyword,
    Function,
    PlSql,
    Package,
    Other,
    Plain,
}

#[rustfmt::skip]
fn group(upper: &str) -> Group {
    match upper {
        "ACCESS" | "ADD" | "AFTER" | "ALL" | "ALTER" | "AND" | "ANY" | "AS" | "ASC" | "AT"
         | "AUDIT" | "AUTHID" | "BEFORE" | "BETWEEN" | "BFILE" | "BLOB" | "BY" | "CASCADE"
         | "CASE" | "CAST" | "CHAR" | "CHECK" | "CLOB" | "CLUSTER" | "COLUMN" | "COMMENT"
         | "COMMIT" | "COMPILE" | "COMPRESS" | "CONNECT" | "CONSTRAINT" | "CREATE" | "CURRENT"
         | "CURRVAL" | "DATABASE" | "DATE" | "DEBUG" | "DECIMAL" | "DEFAULT" | "DELETE"
         | "DISABLE" | "DISTINCT" | "DROP" | "EACH" | "ENABLE" | "EXCEPTIONS" | "EXCLUSIVE"
         | "EXECUTE" | "EXISTS" | "FILE" | "FLOAT" | "FOREIGN" | "FROM" | "GRANT" | "GROUP"
         | "HAVING" | "HEAP" | "IDENTIFIED" | "IMMEDIATE" | "IN" | "INCREMENT" | "INDEX"
         | "INITIAL" | "INITRANS" | "INNER" | "INSERT" | "INTEGER" | "INTERSECT" | "INTO" | "IS"
         | "ISOLATION" | "JOIN" | "KEY" | "LEFT" | "LEVEL" | "LIKE" | "LINK" | "LOCK" | "LONG"
         | "MAXEXTENTS" | "MAXTRANS" | "MERGE" | "MINEXTENTS" | "MINUS" | "MLSLABEL" | "MODE"
         | "MODIFY" | "NCLOB" | "NEXT" | "NEXTVAL" | "NOAUDIT" | "NOCOMPRESS" | "NOCOPY" | "NOT"
         | "NOWAIT" | "NULL" | "NUMBER" | "OF" | "OFFLINE" | "OLD" | "ON" | "ONLINE" | "OPTION"
         | "OR" | "ORDER" | "ORGANIZATION" | "OUTER" | "OVER" | "PARTITION" | "PCTFREE"
         | "PCTINCREASE" | "PCTUSED" | "PRIMARY" | "PRIOR" | "PRIVATE" | "PRIVILEGES" | "PUBLIC"
         | "QUOTA" | "RAW" | "REFERENCES" | "REFERENCING" | "RENAME" | "REPLACE" | "RESOURCE"
         | "RETURNING" | "REVOKE" | "RIGHT" | "ROLLBACK" | "ROW" | "ROWID" | "ROWLABEL" | "ROWNUM"
         | "ROWS" | "SELECT" | "SEQUENCE" | "SESSION" | "SET" | "SHARE" | "SIZE" | "SMALLINT"
         | "SOME" | "START" | "STORAGE" | "SUCCESSFUL" | "SYNONYM" | "SYSDATE" | "TABLE"
         | "TABLESPACE" | "TEMPORARY" | "TO" | "TRIGGER" | "UNION" | "UNIQUE" | "UPDATE"
         | "UROWID" | "USER" | "VALIDATE" | "VALUES" | "VARCHAR" | "VARCHAR2" | "VIEW"
         | "WHENEVER" | "WHERE" | "WITH" | "XOR" => Group::Keyword,
        "ABS" | "ACOS" | "ADD_MONTHS" | "ASCII" | "ASIN" | "ATAN" | "ATAN2" | "AVG" | "BFILENAME"
         | "CEIL" | "CHARTOROWID" | "CHR" | "CONCAT" | "CONVERT" | "CORR" | "COS" | "COSH"
         | "COUNT" | "COVAR_POP" | "COVAR_SAMP" | "CUME_DIST" | "DECODE" | "DENSE_RANK" | "DEREF"
         | "DUMP" | "EMPTY_BLOB" | "EMPTY_CLOB" | "EXP" | "FIRST_VALUE" | "FLOOR" | "GLB"
         | "GREATEST" | "GREATEST_LB" | "GROUPING" | "HEXTORAW" | "INITCAP" | "INSTR" | "INSTRB"
         | "LAG" | "LAST_DAY" | "LAST_VALUE" | "LEAD" | "LEAST" | "LEAST_UB" | "LENGTH"
         | "LENGTHB" | "LN" | "LOG" | "LOWER" | "LPAD" | "LTRIM" | "MAKE_REF" | "MAX" | "MIN"
         | "MOD" | "MONTHS_BETWEEN" | "NEW_TIME" | "NEXT_DAY" | "NLS_CHARSET_DECL_LEN"
         | "NLS_CHARSET_ID" | "NLS_CHARSET_NAME" | "NLS_INITCAP" | "NLS_LOWER" | "NLS_UPPER"
         | "NLSSORT" | "NTILE" | "NUMTODSINTERVAL" | "NUMTOYMINTERVAL" | "NVL" | "NVL2"
         | "PERCENT_RANK" | "POWER" | "RANK" | "RATIO_TO_REPORT" | "RAWTOHEX" | "REFTOHEX"
         | "REGR_AVGX" | "REGR_AVGY" | "REGR_COUNT" | "REGR_INTERCEPT" | "REGR_R2" | "REGR_SLOPE"
         | "REGR_SXX" | "REGR_SXY" | "REGR_SYY" | "ROUND" | "ROW_NUMBER" | "ROWIDTOCHAR" | "RPAD"
         | "RTRIM" | "SIGN" | "SIN" | "SINH" | "SOUNDEX" | "SQRT" | "STDDEV" | "STDDEV_POP"
         | "STDDEV_SAMP" | "SUBSTR" | "SUBSTRB" | "SUM" | "SYS_CONTEXT" | "SYS_GUID" | "TAN"
         | "TANH" | "TO_CHAR" | "TO_DATE" | "TO_LABEL" | "TO_LOB" | "TO_MULTI_BYTE" | "TO_NUMBER"
         | "TO_SINGLE_BYTE" | "TRANSLATE" | "TRIM" | "TRUNC" | "UID" | "UPPER" | "USERENV"
         | "VALUE" | "VAR_POP" | "VAR_SAMP" | "VARIANCE" | "VSIZE" => Group::Function,
        "ABORT" | "ACCEPT" | "ACCESS_INTO_NULL" | "ARRAY" | "ASSERT" | "ASSIGN" | "AUTHORIZATION"
         | "BEGIN" | "BINARY_INTEGER" | "BODY" | "BOOLEAN" | "BULK" | "CHAR_BASE" | "CLOSE"
         | "COLAUTH" | "COLLECT" | "COLLECTION_IS_NULL" | "COLUMNS" | "CONSTANT" | "CRASH"
         | "CURSOR" | "CURSOR_ALREADY_OPEN" | "DATA_BASE" | "DAY" | "DBA" | "DEBUGOFF" | "DEBUGON"
         | "DECLARE" | "DEFINITION" | "DELAY" | "DELTA" | "DESC" | "DIGITS" | "DISPOSE" | "DO"
         | "DUP_VAL_ON_INDEX" | "ELSE" | "ELSIF" | "END" | "ENTRY" | "EXCEPTION"
         | "EXCEPTION_INIT" | "EXIT" | "EXTENDS" | "FALSE" | "FETCH" | "FOR" | "FORALL" | "FORM"
         | "FOUND" | "FUNCTION" | "GENERIC" | "GOTO" | "HOUR" | "IF" | "INDICATOR" | "INTERFACE"
         | "INTERVAL" | "INVALID_CURSOR" | "INVALID_NUMBER" | "ISOPEN" | "JAVA" | "LIMITED"
         | "LOGIN_DENIED" | "LOOP" | "MINUTE" | "MONTH" | "NATURAL" | "NATURALN" | "NEW"
         | "NO_DATA_FOUND" | "NOT_LOGGED_ON" | "NOTFOUND" | "NUMBER_BASE" | "OCIROWID" | "OPAQUE"
         | "OPEN" | "OPERATOR" | "OTHERS" | "OUT" | "PACKAGE" | "PLS_INTEGER" | "POSITIVE"
         | "POSITIVEN" | "PRAGMA" | "PROCEDURE" | "PROGRAM_ERROR" | "RAISE" | "RANGE" | "REAL"
         | "RECORD" | "REF" | "RELEASE" | "REM" | "RESTRICT_REFERENCES" | "RETURN" | "REVERSE"
         | "ROWCOUNT" | "ROWTYPE" | "ROWTYPE_MISMATCH" | "RUN" | "SAVEPOINT" | "SCHEMA" | "SECOND"
         | "SELF_IS_NULL" | "SEPARATE" | "SPACE" | "SQL" | "SQLCODE" | "SQLERRM" | "STATEMENT"
         | "STORAGE_ERROR" | "SUBSCRIPT_BEYOND_COUNT" | "SUBSCRIPT_OUTSIDE_LIMIT" | "SUBTYPE"
         | "SYS_INVALID_ROWID" | "TABAUTH" | "TASK" | "TERMINATE" | "THEN" | "TIME"
         | "TIMEOUT_ON_RESOURCE" | "TIMESTAMP" | "TOO_MANY_ROWS" | "TRUE" | "TYPE" | "USE"
         | "VALUE_ERROR" | "WHEN" | "WHILE" | "WORK" | "WRITE" | "YEAR" | "ZERO_DIVIDE" | "ZONE" => Group::PlSql,
        "DBMS_APPLICATION_INFO" | "DBMS_AQ" | "DBMS_AQADM" | "DBMS_AQIN" | "DBMS_DDL"
         | "DBMS_DEBUG" | "DBMS_DESCRIBE" | "DBMS_JOB" | "DBMS_LOB" | "DBMS_LOCK" | "DBMS_OUTPUT"
         | "DBMS_PIPE" | "DBMS_RANDOM" | "DBMS_REFRESH" | "DBMS_RESOURCE_MANAGER"
         | "DBMS_RESOURCE_MANAGER_PRIVS" | "DBMS_RMGR_GROUP_EXPORT" | "DBMS_RMGR_PACT_EXPORT"
         | "DBMS_RMGR_PLAN_EXPORT" | "DBMS_ROWID" | "DBMS_RULE" | "DBMS_SESSION" | "DBMS_SNAPSHOT"
         | "DBMS_SNAPSHOT_UTL" | "DBMS_SPACE" | "DBMS_SQL" | "DBMS_STATS" | "DBMS_SUMMARY"
         | "DBMS_TRACE" | "DBMS_TRANSACTION" | "DBMS_UTILITY" | "DELETING" | "HTF" | "HTP"
         | "INSERTING" | "RAISE_APPLICATION_ERROR" | "SET_TRANSACTION_USE" | "UPDATING"
         | "UTL_FILE" | "UTL_HTTP" | "UTL_INADDR" | "UTL_RAW" | "UTL_REF" | "UTL_SMTP" | "UTL_TCP" => Group::Package,
        "ADMIN" | "ALLOCATE" | "ANALYZE" | "ARCHIVE" | "ARCHIVELOG" | "AUTOALLOCATE"
         | "AUTOEXTEND" | "BACKUP" | "BECOME" | "BLOCK" | "BUFFER_POOL" | "CACHE" | "CANCEL"
         | "CHANGE" | "CHARACTER" | "CHECKPOINT" | "CHUNK" | "COBOL" | "CONSTRAINTS" | "CONTENTS"
         | "CONTINUE" | "CONTROLFILE" | "CYCLE" | "DATAFILE" | "DEC" | "DEFERRABLE" | "DEFERRED"
         | "DEGREE" | "DICTIONARY" | "DIRECTORY" | "DISMOUNT" | "DOUBLE" | "ESCAPE" | "EVENTS"
         | "EXCEPT" | "EXEC" | "EXPLAIN" | "EXTENT" | "EXTERNALLY" | "FLUSH" | "FORCE" | "FORTRAN"
         | "FREELIST" | "FREELISTS" | "GLOBAL" | "GO" | "GROUPS" | "HASH" | "INCLUDING"
         | "INITIALLY" | "INSTANCE" | "INSTANCES" | "INT" | "KEEP" | "KILL" | "LANGUAGE" | "LAYER"
         | "LESS" | "LISTS" | "LOB" | "LOCAL" | "LOGFILE" | "LOGGING" | "MANAGE" | "MANAGEMENT"
         | "MANUAL" | "MAXDATAFILES" | "MAXINSTANCES" | "MAXLOGFILES" | "MAXLOGHISTORY"
         | "MAXLOGMEMBERS" | "MAXSIZE" | "MAXVALUE" | "MINVALUE" | "MODULE" | "MONITORING"
         | "MOUNT" | "NCHAR" | "NEVER" | "NOARCHIVELOG" | "NOCACHE" | "NOCYCLE" | "NOLOGGING"
         | "NOMAXVALUE" | "NOMINVALUE" | "NOMONITORING" | "NONE" | "NOORDER" | "NOPARALLEL"
         | "NORESETLOGS" | "NORMAL" | "NOSORT" | "NUMERIC" | "NVARCHAR2" | "OFF" | "ONLY"
         | "OPTIMAL" | "OSERROR" | "OVERFLOW" | "OWN" | "PARALLEL" | "PCTTHRESHOLD" | "PCTVERSION"
         | "PERMANENT" | "PLAN" | "PLI" | "PRECISION" | "PRESERVE" | "PROFILE" | "READ"
         | "RECOVER" | "RECYCLE" | "REFRESH" | "RESETLOGS" | "RESIZE" | "RESTRICTED" | "REUSE"
         | "ROLE" | "ROLES" | "SCN" | "SECTION" | "SEGMENT" | "SHARED" | "SNAPSHOT" | "SORT"
         | "SQLERROR" | "SQLSTATE" | "STATEMENT_ID" | "STATISTICS" | "STOP" | "STORE"
         | "SUBPARTITIONS" | "SWITCH" | "SYSTEM" | "TEMPFILE" | "THAN" | "THREAD" | "TRACING"
         | "TRANSACTION" | "TRIGGERS" | "TRUNCATE" | "UNDER" | "UNIFORM" | "UNLIMITED" | "UNTIL"
         | "USING" => Group::Other,
        _ => Group::Plain,
    }
}
