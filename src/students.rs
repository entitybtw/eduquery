//! Работа с учениками: список, карточка, агрегаты, импорт данных.

use anyhow::{bail, Context, Result};
use rusqlite::{params, params_from_iter, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

use crate::columns;
use crate::db::Db;

/// Группа ученика по конкретному предмету.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubjectGroup {
    #[serde(default)]
    pub subject: String,
    #[serde(default, alias = "group", alias = "группа", alias = "класс")]
    pub group_name: String,
}

/// Краткая карточка ученика в списке.
#[derive(Debug, Clone, Serialize)]
pub struct StudentSummary {
    pub id: i64,
    pub external_id: String,
    pub full_name: String,
    /// Класс ученика (поле `group_name` сохранено для совместимости API/БД).
    pub group_name: String,
    /// Группы по предметам: [{subject, group_name}].
    pub subject_groups: Vec<SubjectGroup>,
    pub email: String,
    pub grade: Option<i64>,
    /// Дата рождения в свободном виде (обычно ГГГГ-ММ-ДД).
    pub birth_date: String,
    /// Адрес проживания / регистрации.
    pub address: String,
    /// Сведения о семье: родители, братья и сёстры, особенности воспитания.
    pub family: String,
    /// Учебное заведение.
    pub school: String,
    /// Значения пользовательских столбцов (ключ столбца → значение).
    pub custom: BTreeMap<String, String>,
    /// Подписи пользовательских столбцов (ключ → название).
    pub custom_titles: BTreeMap<String, String>,
    pub activities: i64,
    pub avg_score: Option<f64>,
    pub avg_ratio: Option<f64>,
    pub total_minutes: Option<f64>,
    pub last_activity: Option<String>,
    /// Средняя оценка по 5-балльной шкале.
    pub avg_grade: Option<f64>,
    /// Пропущено уроков всего / из них без уважительной причины.
    pub absences: i64,
    pub absences_unexcused: i64,
    /// Записей в портфолио (достижения, грамоты, благодарности…).
    pub portfolio: i64,
    pub praises: i64,
    pub remarks: i64,
    /// Питание: записей всего / когда питался.
    pub meals: i64,
    pub meals_eaten: i64,
}

/// Полная карточка ученика.
#[derive(Debug, Clone, Serialize)]
pub struct StudentDetail {
    #[serde(flatten)]
    pub summary: StudentSummary,
    pub by_subject: Vec<SubjectStat>,
    pub by_kind: Vec<KindStat>,
    pub timeline: Vec<TimelinePoint>,
    pub recent: Vec<Activity>,
    pub strengths: Vec<String>,
    pub weaknesses: Vec<String>,
    pub grades: Vec<GradeStat>,
    pub grade_items: Vec<Activity>,
    pub absence: AbsenceInfo,
    pub portfolio_items: Vec<Activity>,
    pub behavior: BehaviorInfo,
    pub meals: MealInfo,
}

#[derive(Debug, Clone, Serialize)]
pub struct MealTypeStat {
    pub meal: String,
    pub eaten: i64,
    pub skipped: i64,
}

/// Питание: сколько раз питался, по видам (завтрак/обед…), форма оплаты.
#[derive(Debug, Clone, Serialize)]
pub struct MealInfo {
    pub total: i64,
    pub eaten: i64,
    pub skipped: i64,
    /// Форма оплаты (бесплатное / льготное / платное) — по последней записи.
    pub payment: String,
    pub by_type: Vec<MealTypeStat>,
    pub items: Vec<Activity>,
}

/// Оценки по предмету.
#[derive(Debug, Clone, Serialize)]
pub struct GradeStat {
    pub subject: String,
    pub count: i64,
    pub avg_grade: Option<f64>,
    /// Последние оценки, свежие первыми.
    pub last: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReasonStat {
    pub reason: String,
    pub lessons: i64,
}

/// Пропуски: итоги, причины и список.
#[derive(Debug, Clone, Serialize)]
pub struct AbsenceInfo {
    pub total: i64,
    pub excused: i64,
    pub unexcused: i64,
    pub by_reason: Vec<ReasonStat>,
    pub items: Vec<Activity>,
}

/// Поведение: поощрения, замечания и список записей.
#[derive(Debug, Clone, Serialize)]
pub struct BehaviorInfo {
    pub praises: i64,
    pub remarks: i64,
    pub items: Vec<Activity>,
}

/// Агрегат по предмету.
#[derive(Debug, Clone, Serialize)]
pub struct SubjectStat {
    pub subject: String,
    pub count: i64,
    pub avg_score: Option<f64>,
    pub avg_ratio: Option<f64>,
    pub total_minutes: Option<f64>,
}

/// Агрегат по типу активности.
#[derive(Debug, Clone, Serialize)]
pub struct KindStat {
    pub kind: String,
    pub count: i64,
    pub avg_ratio: Option<f64>,
}

/// Точка временного ряда.
#[derive(Debug, Clone, Serialize)]
pub struct TimelinePoint {
    pub period: String,
    pub count: i64,
    pub avg_ratio: Option<f64>,
}

/// Одна активность.
#[derive(Debug, Clone, Serialize)]
pub struct Activity {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub subject: String,
    pub score: Option<f64>,
    pub max_score: Option<f64>,
    pub grade: Option<i64>,
    pub status: String,
    pub duration_min: Option<f64>,
    pub occurred_at: String,
    pub details: Value,
    pub reason: String,
    pub category: String,
    pub level: String,
    pub comment: String,
    pub amount: f64,
}

const NON_ACADEMIC: &str = "('absence','portfolio','behavior','meal')";

const ACT_COLS: &str = "id, kind, title, subject, score, max_score, grade, status, \
    duration_min, occurred_at, details, reason, category, level, comment, amount";

/// Общий SELECT для карточки/списка ученика (без WHERE).
const SUMMARY_SELECT: &str = "SELECT s.id, s.external_id, s.full_name, s.group_name, s.email, s.grade,
    s.birth_date, s.address, s.family,
    (SELECT COUNT(*) FROM activities a WHERE a.student_id = s.id AND a.kind NOT IN ('absence','portfolio','behavior','meal')) AS acts,
    (SELECT AVG(a.score) FROM activities a WHERE a.student_id = s.id AND a.score IS NOT NULL) AS avg_score,
    (SELECT AVG(a.score / a.max_score) FROM activities a
       WHERE a.student_id = s.id AND a.max_score IS NOT NULL AND a.max_score > 0) AS avg_ratio,
    (SELECT SUM(a.duration_min) FROM activities a WHERE a.student_id = s.id) AS total_min,
    (SELECT MAX(a.occurred_at) FROM activities a WHERE a.student_id = s.id) AS last_at,
    (SELECT AVG(a.grade) FROM activities a WHERE a.student_id = s.id AND a.kind = 'grade' AND a.grade IS NOT NULL) AS avg_grade,
    (SELECT CAST(COALESCE(SUM(a.amount),0) AS INTEGER) FROM activities a WHERE a.student_id = s.id AND a.kind = 'absence') AS absn,
    (SELECT CAST(COALESCE(SUM(a.amount),0) AS INTEGER) FROM activities a WHERE a.student_id = s.id AND a.kind = 'absence' AND a.status = 'unexcused') AS absn_bad,
    (SELECT COUNT(*) FROM activities a WHERE a.student_id = s.id AND a.kind = 'portfolio') AS portf,
    (SELECT COUNT(*) FROM activities a WHERE a.student_id = s.id AND a.kind = 'behavior' AND a.category = 'Поощрение') AS praises,
    (SELECT COUNT(*) FROM activities a WHERE a.student_id = s.id AND a.kind = 'behavior' AND a.category IN ('Замечание','Нарушение')) AS remarks,
    (SELECT COUNT(*) FROM activities a WHERE a.student_id = s.id AND a.kind = 'meal') AS meals,
    (SELECT COUNT(*) FROM activities a WHERE a.student_id = s.id AND a.kind = 'meal' AND a.status = 'ate') AS meals_eaten,
    s.school
    FROM students s";

fn map_summary(r: &Row<'_>) -> rusqlite::Result<StudentSummary> {
    Ok(StudentSummary {
        id: r.get(0)?,
        external_id: r.get(1)?,
        full_name: r.get(2)?,
        group_name: r.get(3)?,
        subject_groups: Vec::new(),
        email: r.get(4)?,
        grade: r.get(5)?,
        birth_date: r.get(6)?,
        address: r.get(7)?,
        family: r.get(8)?,
        school: r.get(22)?,
        custom: BTreeMap::new(),
        custom_titles: BTreeMap::new(),
        activities: r.get(9)?,
        avg_score: r.get(10)?,
        avg_ratio: r.get(11)?,
        total_minutes: r.get(12)?,
        last_activity: r.get(13)?,
        avg_grade: r.get(14)?,
        absences: r.get(15)?,
        absences_unexcused: r.get(16)?,
        portfolio: r.get(17)?,
        praises: r.get(18)?,
        remarks: r.get(19)?,
        meals: r.get(20)?,
        meals_eaten: r.get(21)?,
    })
}

/// Ученик по идентификатору БД.
pub fn get_student(db: &Db, id: i64) -> Result<Option<StudentDetail>> {
    let conn = db.conn();
    let summary: Option<StudentSummary> = conn
        .query_row(
            &format!("{SUMMARY_SELECT} WHERE s.id = ?1"),
            params![id],
            map_summary,
        )
        .optional()?;

    let Some(mut summary) = summary else {
        return Ok(None);
    };
    summary.custom = columns::values_for_student_conn(&conn, id)?;
    summary.subject_groups = load_subject_groups_conn(&conn, id)?;
    summary.custom_titles = columns::list_columns_conn(&conn)?
        .into_iter()
        .map(|c| (c.key, c.title))
        .collect();

    let by_subject: Vec<SubjectStat> = {
        let mut stmt = conn.prepare(
            "SELECT subject, COUNT(*) AS c,
                    AVG(score) AS avg_score,
                    AVG(score / max_score) AS avg_ratio,
                    SUM(duration_min) AS total_min
             FROM activities
             WHERE student_id = ?1 AND subject <> '' AND kind NOT IN ('absence','portfolio','behavior','meal')
             GROUP BY subject ORDER BY c DESC, subject ASC",
        )?;
        let rows = stmt.query_map(params![id], |r| {
            Ok(SubjectStat {
                subject: r.get(0)?,
                count: r.get(1)?,
                avg_score: r.get(2)?,
                avg_ratio: r.get(3)?,
                total_minutes: r.get(4)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let by_kind: Vec<KindStat> = {
        let mut stmt = conn.prepare(
            "SELECT kind, COUNT(*) AS c, AVG(score / max_score) AS avg_ratio
             FROM activities WHERE student_id = ?1
             GROUP BY kind ORDER BY c DESC",
        )?;
        let rows = stmt.query_map(params![id], |r| {
            Ok(KindStat {
                kind: r.get(0)?,
                count: r.get(1)?,
                avg_ratio: r.get(2)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let timeline: Vec<TimelinePoint> = {
        let mut stmt = conn.prepare(
            "SELECT substr(occurred_at, 1, 7) AS period, COUNT(*) AS c,
                    AVG(score / max_score) AS avg_ratio
             FROM activities WHERE student_id = ?1 AND kind NOT IN ('absence','portfolio','behavior','meal')
             GROUP BY period ORDER BY period ASC",
        )?;
        let rows = stmt.query_map(params![id], |r| {
            Ok(TimelinePoint {
                period: r.get(0)?,
                count: r.get(1)?,
                avg_ratio: r.get(2)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let load = |kind_filter: &str, limit: i64| -> Result<Vec<Activity>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT {ACT_COLS} FROM activities WHERE student_id = ?1 AND {kind_filter}
             ORDER BY occurred_at DESC, id DESC LIMIT {limit}"
        ))?;
        let rows = stmt.query_map(params![id], map_activity)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    };
    let recent = load(&format!("kind NOT IN {NON_ACADEMIC}"), 60)?;
    let grade_items = load("kind = 'grade' AND grade IS NOT NULL", 200)?;
    let absence_items = load("kind = 'absence'", 200)?;
    let portfolio_items = load("kind = 'portfolio'", 200)?;
    let behavior_items = load("kind = 'behavior'", 200)?;
    let meal_items = load("kind = 'meal'", 200)?;

    // Оценки по предметам.
    let mut grades: Vec<GradeStat> = Vec::new();
    for g in &grade_items {
        let subj = if g.subject.is_empty() { "Без предмета".to_string() } else { g.subject.clone() };
        let v = g.grade.unwrap_or(0);
        match grades.iter_mut().find(|x| x.subject == subj) {
            Some(x) => {
                x.count += 1;
                x.last.push(v);
            }
            None => grades.push(GradeStat { subject: subj, count: 1, avg_grade: None, last: vec![v] }),
        }
    }
    for g in &mut grades {
        g.avg_grade = Some(g.last.iter().sum::<i64>() as f64 / g.last.len().max(1) as f64);
        g.last.truncate(6);
    }
    grades.sort_by(|a, b| a.subject.cmp(&b.subject));

    // Пропуски.
    let absence = {
        let lessons = |it: &Activity| it.amount.round() as i64;
        let total: i64 = absence_items.iter().map(lessons).sum();
        let unexcused: i64 = absence_items.iter().filter(|a| a.status == "unexcused").map(lessons).sum();
        let mut by_reason: Vec<ReasonStat> = Vec::new();
        for a in &absence_items {
            let r = if a.reason.trim().is_empty() { "не указана".to_string() } else { a.reason.clone() };
            match by_reason.iter_mut().find(|x| x.reason == r) {
                Some(x) => x.lessons += lessons(a),
                None => by_reason.push(ReasonStat { reason: r, lessons: lessons(a) }),
            }
        }
        by_reason.sort_by(|a, b| b.lessons.cmp(&a.lessons));
        AbsenceInfo { total, excused: total - unexcused, unexcused, by_reason, items: absence_items }
    };

    let behavior = BehaviorInfo {
        praises: behavior_items.iter().filter(|b| b.category == "Поощрение").count() as i64,
        remarks: behavior_items
            .iter()
            .filter(|b| b.category == "Замечание" || b.category == "Нарушение")
            .count() as i64,
        items: behavior_items,
    };

    let meals = {
        let eaten = meal_items.iter().filter(|m| m.status == "ate").count() as i64;
        let mut by_type: Vec<MealTypeStat> = Vec::new();
        for m in &meal_items {
            let t = if m.category.is_empty() { "Питание".to_string() } else { m.category.clone() };
            let ate = m.status == "ate";
            match by_type.iter_mut().find(|x| x.meal == t) {
                Some(x) => if ate { x.eaten += 1 } else { x.skipped += 1 },
                None => by_type.push(MealTypeStat { meal: t, eaten: ate as i64, skipped: !ate as i64 }),
            }
        }
        MealInfo {
            total: meal_items.len() as i64,
            eaten,
            skipped: meal_items.len() as i64 - eaten,
            payment: meal_items.iter().map(|m| m.level.clone()).find(|l| !l.is_empty()).unwrap_or_default(),
            by_type,
            items: meal_items,
        }
    };

    let mut detail = StudentDetail {
        summary,
        by_subject,
        by_kind,
        timeline,
        recent,
        strengths: Vec::new(),
        weaknesses: Vec::new(),
        grades,
        grade_items,
        absence,
        portfolio_items,
        behavior,
        meals,
    };

    // Простые эвристики для предпросмотра, ИИ докручивает детали.
    if let Some(ratio) = detail.summary.avg_ratio {
        if ratio >= 0.8 {
            detail.strengths.push(format!(
                "Высокий средний результат ({:.0}% от максимума)",
                ratio * 100.0
            ));
        } else if ratio < 0.55 {
            detail.weaknesses.push(format!(
                "Низкий средний результат ({:.0}% от максимума)",
                ratio * 100.0
            ));
        }
    }
    if let Some(min) = detail.summary.total_minutes {
        if min < 60.0 {
            detail.weaknesses.push("Мало времени, зафиксированного за работами".into());
        } else if min > 1200.0 {
            detail.strengths.push("Большой объём практики".into());
        }
    }
    if let Some(g) = detail.summary.avg_grade {
        if g >= 4.5 {
            detail.strengths.push(format!("Высокая средняя оценка ({g:.1} из 5)"));
        } else if g < 3.5 {
            detail.weaknesses.push(format!("Низкая средняя оценка ({g:.1} из 5)"));
        }
    }
    if detail.absence.unexcused >= 5 {
        detail.weaknesses.push(format!(
            "Много пропусков без уважительной причины: {} ур.",
            detail.absence.unexcused
        ));
    }
    if detail.summary.portfolio >= 3 {
        detail.strengths.push(format!("Богатое портфолио: {} записей", detail.summary.portfolio));
    }
    if detail.behavior.remarks >= 3 {
        detail.weaknesses.push(format!("Замечаний по поведению: {}", detail.behavior.remarks));
    }
    if let Some(last) = &detail.summary.last_activity {
        detail
            .strengths
            .push(format!("Последняя активность: {last}"));
    }

    Ok(Some(detail))
}

fn map_activity(r: &Row<'_>) -> rusqlite::Result<Activity> {
    let details_raw: String = r.get(10)?;
    Ok(Activity {
        id: r.get(0)?,
        kind: r.get(1)?,
        title: r.get(2)?,
        subject: r.get(3)?,
        score: r.get(4)?,
        max_score: r.get(5)?,
        grade: r.get(6)?,
        status: r.get(7)?,
        duration_min: r.get(8)?,
        occurred_at: r.get(9)?,
        details: serde_json::from_str(&details_raw).unwrap_or(Value::Null),
        reason: r.get(11)?,
        category: r.get(12)?,
        level: r.get(13)?,
        comment: r.get(14)?,
        amount: r.get(15)?,
    })
}

/// Список учеников с поиском и сортировкой.
pub fn list_students(
    db: &Db,
    query: &str,
    group: &str,
    sort: &str,
) -> Result<Vec<StudentSummary>> {
    let conn = db.conn();
    let mut sql = format!("{SUMMARY_SELECT} WHERE 1=1");

    let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if !query.is_empty() {
        sql.push_str(
            " AND (s.full_name LIKE ? OR s.external_id LIKE ? OR s.group_name LIKE ? \
             OR s.family LIKE ? OR s.address LIKE ? OR s.school LIKE ? \
             OR EXISTS (SELECT 1 FROM student_groups sg WHERE sg.student_id = s.id \
                        AND (sg.subject LIKE ? OR sg.group_name LIKE ?)))",
        );
        let like = format!("%{query}%");
        for _ in 0..8 {
            args.push(Box::new(like.clone()));
        }
    }
    if !group.is_empty() {
        sql.push_str(" AND s.group_name = ?");
        args.push(Box::new(group.to_string()));
    }

    sql.push_str(match sort {
        "name" => " ORDER BY s.full_name ASC",
        "ratio" => " ORDER BY avg_ratio DESC NULLS LAST, s.full_name ASC",
        "ratio_asc" => " ORDER BY avg_ratio ASC NULLS LAST, s.full_name ASC",
        "activities" => " ORDER BY acts DESC, s.full_name ASC",
        "recent" => " ORDER BY last_at DESC NULLS LAST",
        _ => " ORDER BY s.id ASC",
    });

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args.iter()), map_summary)?;
    let mut list = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let values = columns::all_values_conn(&conn)?;
    let all_groups = all_subject_groups_conn(&conn)?;
    let titles: BTreeMap<String, String> = columns::list_columns_conn(&conn)?
        .into_iter()
        .map(|c| (c.key, c.title))
        .collect();
    for s in &mut list {
        s.custom = values.get(&s.id).cloned().unwrap_or_default();
        s.subject_groups = all_groups.get(&s.id).cloned().unwrap_or_default();
        s.custom_titles = titles.clone();
    }
    Ok(list)
}

/// Группы по предметам одного ученика.
pub fn load_subject_groups_conn(conn: &rusqlite::Connection, student_id: i64) -> Result<Vec<SubjectGroup>> {
    let mut stmt = conn.prepare(
        "SELECT subject, group_name FROM student_groups
         WHERE student_id = ?1 ORDER BY position ASC, subject COLLATE NOCASE",
    )?;
    let rows = stmt.query_map(params![student_id], |r| {
        Ok(SubjectGroup {
            subject: r.get(0)?,
            group_name: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn all_subject_groups_conn(
    conn: &rusqlite::Connection,
) -> Result<HashMap<i64, Vec<SubjectGroup>>> {
    let mut stmt = conn.prepare(
        "SELECT student_id, subject, group_name FROM student_groups
         ORDER BY student_id, position ASC, subject COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            SubjectGroup {
                subject: r.get(1)?,
                group_name: r.get(2)?,
            },
        ))
    })?;
    let mut out: HashMap<i64, Vec<SubjectGroup>> = HashMap::new();
    for row in rows {
        let (sid, g) = row?;
        out.entry(sid).or_default().push(g);
    }
    Ok(out)
}

fn clean_subject_groups(groups: &[SubjectGroup]) -> Vec<SubjectGroup> {
    let mut out: Vec<SubjectGroup> = Vec::new();
    for g in groups {
        let subject = g.subject.trim().to_string();
        let group_name = g.group_name.trim().to_string();
        if subject.is_empty() && group_name.is_empty() {
            continue;
        }
        if subject.is_empty() || group_name.is_empty() {
            continue;
        }
        if let Some(existing) = out
            .iter_mut()
            .find(|x| x.subject.eq_ignore_ascii_case(&subject) || x.subject.to_lowercase() == subject.to_lowercase())
        {
            existing.subject = subject;
            existing.group_name = group_name;
        } else {
            out.push(SubjectGroup { subject, group_name });
        }
    }
    out
}

fn save_subject_groups_conn(
    conn: &rusqlite::Connection,
    student_id: i64,
    groups: &[SubjectGroup],
) -> Result<()> {
    conn.execute(
        "DELETE FROM student_groups WHERE student_id = ?1",
        params![student_id],
    )?;
    for (pos, g) in clean_subject_groups(groups).iter().enumerate() {
        conn.execute(
            "INSERT INTO student_groups(student_id, subject, group_name, position)
             VALUES (?1, ?2, ?3, ?4)",
            params![student_id, g.subject, g.group_name, pos as i64],
        )?;
    }
    Ok(())
}

/// Разобрать группы по предметам из строки CSV/JSON: «Английский язык: Группа 1; Информатика: Группа 2».
pub fn parse_subject_groups(raw: &str) -> Vec<SubjectGroup> {
    let mut out = Vec::new();
    for part in raw.split([';', '\n']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (subject, group) = match part.split_once(':') {
            Some((s, g)) => (s, g),
            None => match part.split_once(" — ") {
                Some((s, g)) => (s, g),
                None => match part.split_once(" - ") {
                    Some((s, g)) => (s, g),
                    None => continue,
                },
            },
        };
        let subject = subject.trim();
        let group_name = group.trim();
        if !subject.is_empty() && !group_name.is_empty() {
            out.push(SubjectGroup {
                subject: subject.to_string(),
                group_name: group_name.to_string(),
            });
        }
    }
    clean_subject_groups(&out)
}

/// Строка для CSV-экспорта групп по предметам.
pub fn format_subject_groups(groups: &[SubjectGroup]) -> String {
    groups
        .iter()
        .map(|g| format!("{}: {}", g.subject, g.group_name))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Список классов.
pub fn list_groups(db: &Db) -> Result<Vec<String>> {
    let conn = db.conn();
    let mut stmt = conn.prepare("SELECT DISTINCT group_name FROM students WHERE group_name <> '' ORDER BY group_name")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Сводка по всем ученикам.
#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub students: i64,
    pub activities: i64,
    pub avg_ratio: Option<f64>,
    pub avg_minutes: Option<f64>,
    pub top_groups: Vec<GroupStat>,
    pub kind_breakdown: Vec<KindStat>,
    pub avg_grade: Option<f64>,
    pub absences: i64,
    pub absences_unexcused: i64,
    pub portfolio: i64,
    pub remarks: i64,
    pub praises: i64,
    pub meals: i64,
    pub meals_eaten: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupStat {
    pub group_name: String,
    pub students: i64,
    pub avg_ratio: Option<f64>,
}

pub fn overview(db: &Db) -> Result<Overview> {
    let conn = db.conn();
    let students: i64 = conn.query_row("SELECT COUNT(*) FROM students", [], |r| r.get(0))?;
    let activities: i64 = conn.query_row(
        "SELECT COUNT(*) FROM activities WHERE kind NOT IN ('absence','portfolio','behavior','meal')",
        [],
        |r| r.get(0),
    )?;
    let avg_grade: Option<f64> = conn.query_row(
        "SELECT AVG(grade) FROM activities WHERE kind = 'grade' AND grade IS NOT NULL",
        [],
        |r| r.get(0),
    )?;
    let sum_i = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
    let absences = sum_i("SELECT CAST(COALESCE(SUM(amount),0) AS INTEGER) FROM activities WHERE kind = 'absence'");
    let absences_unexcused = sum_i("SELECT CAST(COALESCE(SUM(amount),0) AS INTEGER) FROM activities WHERE kind = 'absence' AND status = 'unexcused'");
    let portfolio = sum_i("SELECT COUNT(*) FROM activities WHERE kind = 'portfolio'");
    let praises = sum_i("SELECT COUNT(*) FROM activities WHERE kind = 'behavior' AND category = 'Поощрение'");
    let remarks = sum_i("SELECT COUNT(*) FROM activities WHERE kind = 'behavior' AND category IN ('Замечание','Нарушение')");
    let meals = sum_i("SELECT COUNT(*) FROM activities WHERE kind = 'meal'");
    let meals_eaten = sum_i("SELECT COUNT(*) FROM activities WHERE kind = 'meal' AND status = 'ate'");
    let avg_ratio: Option<f64> = conn.query_row(
        "SELECT AVG(score / max_score) FROM activities WHERE max_score IS NOT NULL AND max_score > 0",
        [],
        |r| r.get(0),
    )?;
    let avg_minutes: Option<f64> =
        conn.query_row("SELECT AVG(total) FROM (SELECT SUM(duration_min) total FROM activities GROUP BY student_id)", [], |r| r.get(0))?;

    let top_groups: Vec<GroupStat> = {
        let mut stmt = conn.prepare(
            "SELECT s.group_name, COUNT(DISTINCT s.id) AS n,
                    AVG(a.score / a.max_score) AS avg_ratio
             FROM students s JOIN activities a ON a.student_id = s.id
             WHERE s.group_name <> '' AND a.max_score IS NOT NULL AND a.max_score > 0
             GROUP BY s.group_name ORDER BY avg_ratio DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(GroupStat {
                group_name: r.get(0)?,
                students: r.get(1)?,
                avg_ratio: r.get(2)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let kind_breakdown: Vec<KindStat> = {
        let mut stmt = conn.prepare(
            "SELECT kind, COUNT(*) c, AVG(score / max_score) avg_ratio FROM activities GROUP BY kind ORDER BY c DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(KindStat {
                kind: r.get(0)?,
                count: r.get(1)?,
                avg_ratio: r.get(2)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    Ok(Overview {
        students,
        activities,
        avg_ratio,
        avg_minutes,
        top_groups,
        kind_breakdown,
        avg_grade,
        absences,
        absences_unexcused,
        portfolio,
        remarks,
        praises,
        meals,
        meals_eaten,
    })
}

// ───────────────────────────── Статистика ─────────────────────────────

/// Агрегаты для вкладки «Статистика»; `group` пустая строка — все классы.
pub fn stats(db: &Db, group: &str) -> Result<Value> {
    use serde_json::json;
    let students = list_students(db, "", group, "")?;
    let conn = db.conn();
    // Общая выборка: активности учеников выбранного класса.
    const FROM: &str = "FROM activities a JOIN students s ON s.id = a.student_id \
                        WHERE (?1 = '' OR s.group_name = ?1)";

    let rows = |sql: String, map: &dyn Fn(&Row<'_>) -> rusqlite::Result<Value>| -> Result<Vec<Value>> {
        let mut stmt = conn.prepare(&sql)?;
        let it = stmt.query_map(params![group], |r| map(r))?;
        Ok(it.collect::<rusqlite::Result<Vec<_>>>()?)
    };

    let grade_dist = rows(
        format!("SELECT a.grade, COUNT(*) {FROM} AND a.kind = 'grade' AND a.grade BETWEEN 1 AND 5 GROUP BY a.grade ORDER BY a.grade"),
        &|r| Ok(json!({"grade": r.get::<_, i64>(0)?, "count": r.get::<_, i64>(1)?})),
    )?;
    let grade_by_subject = rows(
        format!("SELECT a.subject, AVG(a.grade), COUNT(*) {FROM} AND a.kind = 'grade' AND a.grade IS NOT NULL AND a.subject <> '' GROUP BY a.subject ORDER BY AVG(a.grade) DESC"),
        &|r| Ok(json!({"subject": r.get::<_, String>(0)?, "avg_grade": r.get::<_, f64>(1)?, "count": r.get::<_, i64>(2)?})),
    )?;
    let absences_by_reason = rows(
        format!("SELECT CASE WHEN a.reason = '' THEN 'не указана' ELSE a.reason END, CAST(SUM(a.amount) AS INTEGER) {FROM} AND a.kind = 'absence' GROUP BY 1 ORDER BY 2 DESC"),
        &|r| Ok(json!({"reason": r.get::<_, String>(0)?, "lessons": r.get::<_, i64>(1)?})),
    )?;
    let absences_by_month = rows(
        format!("SELECT substr(a.occurred_at,1,7), CAST(SUM(CASE WHEN a.status='unexcused' THEN 0 ELSE a.amount END) AS INTEGER), CAST(SUM(CASE WHEN a.status='unexcused' THEN a.amount ELSE 0 END) AS INTEGER) {FROM} AND a.kind = 'absence' GROUP BY 1 ORDER BY 1"),
        &|r| Ok(json!({"period": r.get::<_, String>(0)?, "excused": r.get::<_, i64>(1)?, "unexcused": r.get::<_, i64>(2)?})),
    )?;
    let portfolio_by_category = rows(
        format!("SELECT CASE WHEN a.category = '' THEN 'Без категории' ELSE a.category END, COUNT(*) {FROM} AND a.kind = 'portfolio' GROUP BY 1 ORDER BY 2 DESC"),
        &|r| Ok(json!({"category": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)?})),
    )?;
    let portfolio_by_level = rows(
        format!("SELECT CASE WHEN a.level = '' THEN 'Не указан' ELSE a.level END, COUNT(*) {FROM} AND a.kind = 'portfolio' GROUP BY 1 ORDER BY 2 DESC"),
        &|r| Ok(json!({"level": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)?})),
    )?;
    let meals_by_type = rows(
        format!("SELECT CASE WHEN a.category = '' THEN 'Питание' ELSE a.category END, SUM(a.status = 'ate'), SUM(a.status <> 'ate') {FROM} AND a.kind = 'meal' GROUP BY 1 ORDER BY 2 + 3 DESC"),
        &|r| Ok(json!({"meal": r.get::<_, String>(0)?, "eaten": r.get::<_, i64>(1)?, "skipped": r.get::<_, i64>(2)?})),
    )?;
    let meals_by_payment = rows(
        format!("SELECT CASE WHEN a.level = '' THEN 'Не указана' ELSE a.level END, SUM(a.status = 'ate'), SUM(a.status <> 'ate') {FROM} AND a.kind = 'meal' GROUP BY 1 ORDER BY 2 + 3 DESC"),
        &|r| Ok(json!({"payment": r.get::<_, String>(0)?, "eaten": r.get::<_, i64>(1)?, "skipped": r.get::<_, i64>(2)?})),
    )?;
    let behavior_by_month = rows(
        format!("SELECT substr(a.occurred_at,1,7), SUM(a.category = 'Поощрение'), SUM(a.category = 'Замечание'), SUM(a.category = 'Нарушение') {FROM} AND a.kind = 'behavior' GROUP BY 1 ORDER BY 1"),
        &|r| Ok(json!({"period": r.get::<_, String>(0)?, "praise": r.get::<_, i64>(1)?, "remark": r.get::<_, i64>(2)?, "violation": r.get::<_, i64>(3)?})),
    )?;
    let by_month = rows(
        format!("SELECT substr(a.occurred_at,1,7), AVG(CASE WHEN a.max_score > 0 THEN a.score / a.max_score END), AVG(CASE WHEN a.kind='grade' THEN a.grade END) {FROM} AND a.kind NOT IN ('absence','portfolio','behavior','meal') GROUP BY 1 ORDER BY 1"),
        &|r| Ok(json!({"period": r.get::<_, String>(0)?, "avg_ratio": r.get::<_, Option<f64>>(1)?, "avg_grade": r.get::<_, Option<f64>>(2)?})),
    )?;
    drop(conn);

    // По классам (без фильтра по классу — сравнение классов между собой).
    let all = list_students(db, "", "", "")?;
    let mut groups: Vec<Value> = Vec::new();
    let mut names: Vec<String> = all.iter().map(|s| s.group_name.clone()).filter(|g| !g.is_empty()).collect();
    names.sort();
    names.dedup();
    for g in names {
        let m: Vec<&StudentSummary> = all.iter().filter(|s| s.group_name == g).collect();
        let n = m.len() as f64;
        let grades: Vec<f64> = m.iter().filter_map(|s| s.avg_grade).collect();
        let ratios: Vec<f64> = m.iter().filter_map(|s| s.avg_ratio).collect();
        let avg = |v: &Vec<f64>| if v.is_empty() { Value::Null } else { json!(v.iter().sum::<f64>() / v.len() as f64) };
        groups.push(json!({
            "group": g,
            "students": m.len(),
            "avg_grade": avg(&grades),
            "avg_ratio": avg(&ratios),
            "absences": m.iter().map(|s| s.absences).sum::<i64>(),
            "absences_unexcused": m.iter().map(|s| s.absences_unexcused).sum::<i64>(),
            "absences_per_student": m.iter().map(|s| s.absences).sum::<i64>() as f64 / n.max(1.0),
            "portfolio": m.iter().map(|s| s.portfolio).sum::<i64>(),
            "praises": m.iter().map(|s| s.praises).sum::<i64>(),
            "remarks": m.iter().map(|s| s.remarks).sum::<i64>(),
            "meals": m.iter().map(|s| s.meals).sum::<i64>(),
            "meals_eaten": m.iter().map(|s| s.meals_eaten).sum::<i64>(),
        }));
    }

    let grades: Vec<f64> = students.iter().filter_map(|s| s.avg_grade).collect();
    let totals = json!({
        "students": students.len(),
        "avg_grade": if grades.is_empty() { Value::Null } else { json!(grades.iter().sum::<f64>() / grades.len() as f64) },
        "absences": students.iter().map(|s| s.absences).sum::<i64>(),
        "absences_unexcused": students.iter().map(|s| s.absences_unexcused).sum::<i64>(),
        "portfolio": students.iter().map(|s| s.portfolio).sum::<i64>(),
        "praises": students.iter().map(|s| s.praises).sum::<i64>(),
        "remarks": students.iter().map(|s| s.remarks).sum::<i64>(),
        "meals": students.iter().map(|s| s.meals).sum::<i64>(),
        "meals_eaten": students.iter().map(|s| s.meals_eaten).sum::<i64>(),
    });

    Ok(json!({
        "group": group,
        "totals": totals,
        "grade_dist": grade_dist,
        "grade_by_subject": grade_by_subject,
        "absences_by_reason": absences_by_reason,
        "absences_by_month": absences_by_month,
        "portfolio_by_category": portfolio_by_category,
        "portfolio_by_level": portfolio_by_level,
        "behavior_by_month": behavior_by_month,
        "meals_by_type": meals_by_type,
        "meals_by_payment": meals_by_payment,
        "by_month": by_month,
        "by_group": groups,
        "students": students,
    }))
}

// ───────────────────────────── Импорт данных ─────────────────────────────

/// Одна запись, приходящая из импорта. Заголовки колонок приводятся к виду
/// `макс_балл` (см. `labels::norm_header`), поэтому подходят и русские, и английские названия.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ImportRow {
    #[serde(default, alias = "student_id", alias = "id", alias = "id_ученика", alias = "ид_ученика", alias = "внешний_id", alias = "идентификатор", alias = "табельный_номер")]
    pub external_id: Option<String>,
    #[serde(default, alias = "name", alias = "фио", alias = "ученик", alias = "имя")]
    pub full_name: Option<String>,
    #[serde(default, alias = "group", alias = "группа", alias = "class", alias = "класс")]
    pub group_name: Option<String>,
    #[serde(
        default,
        alias = "группы_по_предметам",
        alias = "предметные_группы",
        alias = "subject_groups",
        deserialize_with = "de_subject_groups"
    )]
    pub subject_groups: Option<Vec<SubjectGroup>>,
    #[serde(default, alias = "email", alias = "эл_почта", alias = "почта", alias = "e_mail", alias = "электронная_почта")]
    pub email: Option<String>,
    #[serde(default, alias = "birth_date", alias = "дата_рождения", alias = "день_рождения", alias = "дата_рождения_ученика")]
    pub birth_date: Option<String>,
    #[serde(default, alias = "address", alias = "адрес", alias = "адрес_проживания", alias = "место_проживания", alias = "домашний_адрес")]
    pub address: Option<String>,
    #[serde(default, alias = "family", alias = "семья", alias = "состав_семьи", alias = "сведения_о_семье", alias = "семья_ученика", alias = "родители")]
    pub family: Option<String>,
    #[serde(default, alias = "school", alias = "школа", alias = "учебное_заведение", alias = "образовательная_организация", alias = "образовательное_учреждение")]
    pub school: Option<String>,
    #[serde(default, alias = "subject", alias = "course", alias = "предмет", alias = "дисциплина")]
    pub subject: Option<String>,
    #[serde(default, alias = "title", alias = "task", alias = "название", alias = "задание", alias = "тема", alias = "наименование")]
    pub title: Option<String>,
    #[serde(default, alias = "kind", alias = "type", alias = "тип", alias = "тип_записи")]
    pub kind: Option<String>,
    #[serde(default, alias = "score", alias = "балл", alias = "баллы", alias = "результат", deserialize_with = "de_opt_f64")]
    pub score: Option<f64>,
    #[serde(default, alias = "max_score", alias = "макс_балл", alias = "max", alias = "максимальный_балл", deserialize_with = "de_opt_f64")]
    pub max_score: Option<f64>,
    #[serde(default, alias = "grade", alias = "оценка", alias = "отметка", deserialize_with = "de_opt_i64")]
    pub grade: Option<i64>,
    #[serde(default, alias = "status", alias = "статус", alias = "статус_работы")]
    pub status: Option<String>,
    #[serde(default, alias = "duration", alias = "duration_min", alias = "время_мин", alias = "время", alias = "длительность", alias = "minutes", deserialize_with = "de_opt_f64")]
    pub duration_min: Option<f64>,
    #[serde(default, alias = "date", alias = "дата", alias = "occurred_at", alias = "timestamp", alias = "дата_записи")]
    pub occurred_at: Option<String>,
    /// Пропуски: сколько уроков.
    #[serde(default, alias = "amount", alias = "пропущено_уроков", alias = "уроков", alias = "кол_во_уроков", alias = "количество", deserialize_with = "de_opt_f64")]
    pub amount: Option<f64>,
    #[serde(default, alias = "reason", alias = "причина", alias = "причина_пропуска")]
    pub reason: Option<String>,
    /// «да/нет» — уважительная ли причина пропуска.
    #[serde(default, alias = "excused", alias = "уважительная", alias = "уважительный", alias = "уважительная_причина", deserialize_with = "de_opt_string")]
    pub excused: Option<String>,
    #[serde(default, alias = "category", alias = "категория", alias = "вид")]
    pub category: Option<String>,
    #[serde(default, alias = "level", alias = "уровень", alias = "уровень_оплата", alias = "оплата", alias = "форма_питания", alias = "форма_оплаты")]
    pub level: Option<String>,
    #[serde(default, alias = "comment", alias = "комментарий", alias = "описание", alias = "примечание")]
    pub comment: Option<String>,
}

fn de_opt_f64<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<f64>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => {
            let t = s.trim().replace(',', ".");
            if t.is_empty() { None } else { t.parse().ok() }
        }
        _ => None,
    })
}

fn de_opt_i64<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<i64>, D::Error> {
    de_opt_f64(d).map(|v| v.map(|x| x.round() as i64))
}

/// Группы по предметам из JSON-массива или строки CSV.
fn de_subject_groups<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Vec<SubjectGroup>>, D::Error> {
    let value = Option::<Value>::deserialize(d)?;
    Ok(match value {
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for item in items {
                match serde_json::from_value::<SubjectGroup>(item) {
                    Ok(g) if !g.subject.trim().is_empty() && !g.group_name.trim().is_empty() => out.push(g),
                    _ => {}
                }
            }
            Some(out)
        }
        Some(Value::String(s)) => Some(parse_subject_groups(&s)),
        Some(Value::Null) | None => None,
        _ => None,
    })
}

/// Строка или bool/число из JSON → строка.
fn de_opt_string<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<String>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        Some(Value::String(s)) => Some(s),
        Some(Value::Bool(b)) => Some(b.to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

/// Результат импорта.
#[derive(Debug, Clone, Serialize)]
pub struct ImportResult {
    pub rows_read: usize,
    pub students_created: usize,
    pub students_updated: usize,
    pub activities_created: usize,
    pub errors: Vec<String>,
}

impl ImportResult {
    fn new() -> Self {
        Self { rows_read: 0, students_created: 0, students_updated: 0, activities_created: 0, errors: Vec::new() }
    }
}

/// Импортировать CSV (разделитель «,» или «;», заголовки по-русски или по-английски).
pub fn import_csv(db: &Db, content: &str) -> Result<ImportResult> {
    let content = content.trim_start_matches('\u{feff}');
    // Excel в русской локали сохраняет CSV с «;».
    let first = content.lines().next().unwrap_or("");
    let delim = if first.matches(';').count() > first.matches(',').count() { b';' } else { b',' };
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delim)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(content.as_bytes());

    let headers = reader
        .headers()
        .context("не удалось прочитать заголовки CSV")?
        .clone();

    let mut result = ImportResult::new();

    for (idx, rec) in reader.records().enumerate() {
        let rec = match rec {
            Ok(r) => r,
            Err(e) => {
                result.errors.push(format!("строка {}: {e}", idx + 2));
                continue;
            }
        };
        if rec.iter().all(|v| v.trim().is_empty()) {
            continue; // пустая строка
        }
        result.rows_read += 1;

        let mut map = serde_json::Map::new();
        for (h, v) in headers.iter().zip(rec.iter()) {
            map.insert(crate::labels::norm_header(h), Value::String(v.to_string()));
        }
        let custom = columns::map_headers_to_keys(db, &map).unwrap_or_default();
        let row: ImportRow = match serde_json::from_value(Value::Object(map)) {
            Ok(r) => r,
            Err(e) => {
                result.errors.push(format!("строка {}: не разобрана ({e})", idx + 2));
                continue;
            }
        };
        import_one(db, &row, &custom, idx + 2, &mut result);
    }

    Ok(result)
}

/// Импортировать JSON-массив объектов (ключи по-русски или по-английски).
pub fn import_json(db: &Db, text: &str) -> Result<ImportResult> {
    let items: Vec<serde_json::Map<String, Value>> =
        serde_json::from_str(text).context("не удалось разобрать JSON (нужен массив объектов)")?;
    let mut result = ImportResult::new();
    for (i, obj) in items.into_iter().enumerate() {
        result.rows_read += 1;
        let map: serde_json::Map<String, Value> = obj
            .into_iter()
            .map(|(k, v)| (crate::labels::norm_header(&k), v))
            .collect();
        let custom = columns::map_headers_to_keys(db, &map).unwrap_or_default();
        match serde_json::from_value::<ImportRow>(Value::Object(map)) {
            Ok(row) => import_one(db, &row, &custom, i + 1, &mut result),
            Err(e) => result.errors.push(format!("запись {}: не разобрана ({e})", i + 1)),
        }
    }
    Ok(result)
}

fn import_one(
    db: &Db,
    row: &ImportRow,
    custom: &HashMap<String, String>,
    line: usize,
    result: &mut ImportResult,
) {
    match upsert_student(db, row, custom, result) {
        Ok(Some(student_id)) => match insert_activity(db, student_id, row) {
            Ok(_) => result.activities_created += 1,
            Err(e) => result.errors.push(format!("строка {line}: {e}")),
        },
        Ok(None) => result.errors.push(format!(
            "строка {line}: не удалось определить ученика (нужны «ID ученика» или «ФИО»)"
        )),
        Err(e) => result.errors.push(format!("строка {line}: {e}")),
    }
}

/// Добавить запись существующему ученику (форма в карточке).
pub fn add_record(db: &Db, student_id: i64, row: &ImportRow) -> Result<()> {
    insert_activity(db, student_id, row).map(|_| ())
}

/// Добавить запись с дополнительными JSON-деталями (например, из OCR-скана).
pub fn add_record_with_details(
    db: &Db,
    student_id: i64,
    row: &ImportRow,
    details: &Value,
) -> Result<i64> {
    insert_activity_with_details(db, student_id, row, details)
}

/// Поля профиля ученика, которые можно отредактировать в карточке.
/// `None` — не менять, пустая строка — очистить.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ProfileUpdate {
    #[serde(default)]
    pub full_name: Option<String>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub grade: Option<i64>,
    #[serde(default)]
    pub birth_date: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub family: Option<String>,
    #[serde(default)]
    pub school: Option<String>,
    #[serde(default, alias = "группы_по_предметам", alias = "subject_groups")]
    pub subject_groups: Option<Vec<SubjectGroup>>,
    #[serde(default)]
    pub custom: Option<HashMap<String, String>>,
}

/// Обновить профиль ученика. Возвращает `false`, если ученика нет.
pub fn update_profile(db: &Db, id: i64, p: &ProfileUpdate) -> Result<bool> {
    let clean = |v: &Option<String>| v.as_ref().map(|s| s.trim().to_string());
    let grade = p.grade.filter(|g| (1..=11).contains(g));
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    let changed = tx.execute(
        "UPDATE students SET
            full_name  = COALESCE(?2, full_name),
            group_name = COALESCE(?3, group_name),
            email      = COALESCE(?4, email),
            grade      = COALESCE(?5, grade),
            birth_date = COALESCE(?6, birth_date),
            address    = COALESCE(?7, address),
            family     = COALESCE(?8, family),
            school     = COALESCE(?9, school),
            updated_at = datetime('now')
         WHERE id = ?1",
        params![
            id,
            clean(&p.full_name),
            clean(&p.group_name),
            clean(&p.email),
            grade,
            clean(&p.birth_date),
            clean(&p.address),
            clean(&p.family),
            clean(&p.school),
        ],
    )?;
    if changed > 0 {
        if let Some(custom) = &p.custom {
            columns::set_values_conn(&tx, id, custom)?;
        }
        if let Some(groups) = &p.subject_groups {
            save_subject_groups_conn(&tx, id, groups)?;
        }
    }
    tx.commit()?;
    Ok(changed > 0)
}

/// Данные для создания ученика вручную или из скана документа.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewStudent {
    #[serde(default, alias = "id", alias = "student_id")]
    pub external_id: Option<String>,
    #[serde(default, alias = "name", alias = "фио", alias = "ученик", alias = "имя")]
    pub full_name: String,
    #[serde(default, alias = "group", alias = "класс", alias = "группа")]
    pub group_name: String,
    #[serde(default, alias = "email", alias = "почта")]
    pub email: String,
    #[serde(default, alias = "grade", alias = "класс_обучения")]
    pub grade: Option<i64>,
    #[serde(default, alias = "birth_date", alias = "дата_рождения")]
    pub birth_date: String,
    #[serde(default, alias = "address", alias = "адрес")]
    pub address: String,
    #[serde(default, alias = "family", alias = "семья")]
    pub family: String,
    #[serde(default, alias = "school", alias = "школа")]
    pub school: String,
    #[serde(default, alias = "subject_groups", alias = "группы_по_предметам", alias = "предметные_группы")]
    pub subject_groups: Vec<SubjectGroup>,
}

/// Создать ученика. Если внешний ID не указан, генерируется свободный `AUTO-…`.
pub fn create_student(db: &Db, req: &NewStudent) -> Result<i64> {
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    let full_name = req.full_name.trim();
    if full_name.is_empty() {
        bail!("укажите ФИО ученика");
    }
    let external_id = req.external_id.as_deref().map(str::trim).unwrap_or("");
    let eid = if !external_id.is_empty() {
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM students WHERE external_id = ?1",
                params![external_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if exists {
            bail!("ученик с таким ID уже существует: {external_id}");
        }
        external_id.to_string()
    } else {
        let count: i64 = tx.query_row("SELECT COUNT(*) FROM students", [], |r| r.get(0))?;
        let mut n = count + 1;
        loop {
            let candidate = format!("AUTO-{n:04}");
            let exists: bool = tx
                .query_row(
                    "SELECT 1 FROM students WHERE external_id = ?1",
                    params![candidate],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if !exists {
                break candidate;
            }
            n += 1;
        }
    };
    let grade = req.grade.filter(|g| (1..=11).contains(g));
    tx.execute(
        "INSERT INTO students(external_id, full_name, group_name, email, grade,
                              birth_date, address, family, school)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            eid,
            full_name,
            req.group_name.trim(),
            req.email.trim(),
            grade,
            req.birth_date.trim(),
            req.address.trim(),
            req.family.trim(),
            req.school.trim(),
        ],
    )
    .with_context(|| format!("не удалось создать ученика «{full_name}»"))?;
    let id = tx.last_insert_rowid();
    columns::apply_defaults_conn(&tx, id)?;
    save_subject_groups_conn(&tx, id, &req.subject_groups)?;
    tx.commit()?;
    Ok(id)
}

/// Удалить ученика вместе с его записями и анализами; сканы остаются в истории.
pub fn delete_student(db: &Db, id: i64) -> Result<bool> {
    let conn = db.conn();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE ocr_scans SET student_id = NULL, applied = 0, applied_activity_id = NULL,
                auto_applied = 0,
                status = CASE WHEN status = 'applied' THEN 'recognized' ELSE status END
         WHERE student_id = ?1",
        params![id],
    )?;
    let changed = tx.execute("DELETE FROM students WHERE id = ?1", params![id])?;
    tx.commit()?;
    Ok(changed > 0)
}

/// Удалить запись.
pub fn delete_record(db: &Db, id: i64) -> Result<bool> {
    Ok(db.conn().execute("DELETE FROM activities WHERE id = ?1", params![id])? > 0)
}

fn upsert_student(
    db: &Db,
    row: &ImportRow,
    custom: &HashMap<String, String>,
    result: &mut ImportResult,
) -> Result<Option<i64>> {
    let conn = db.conn();
    let external_id = row
        .external_id
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let full_name = row
        .full_name
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());

    if external_id.is_none() && full_name.is_none() {
        return Ok(None);
    }

    // Ищем по external_id, иначе по имени.
    let existing: Option<i64> = if let Some(eid) = external_id {
        conn.query_row("SELECT id FROM students WHERE external_id = ?1", params![eid], |r| r.get(0))
            .optional()?
    } else {
        conn.query_row(
            "SELECT id FROM students WHERE full_name = ?1 ORDER BY id LIMIT 1",
            params![full_name.unwrap()],
            |r| r.get(0),
        )
        .optional()?
    };

    let group = row.group_name.clone().unwrap_or_default();
    let email = row.email.clone().unwrap_or_default();
    let birth_date = row.birth_date.clone().unwrap_or_default();
    let address = row.address.clone().unwrap_or_default();
    let family = row.family.clone().unwrap_or_default();
    let school = row.school.clone().unwrap_or_default();

    if let Some(id) = existing {
        conn.execute(
            "UPDATE students SET
                full_name  = COALESCE(NULLIF(?2,''), full_name),
                group_name = CASE WHEN ?3 <> '' THEN ?3 ELSE group_name END,
                email      = CASE WHEN ?4 <> '' THEN ?4 ELSE email END,
                birth_date = CASE WHEN ?5 <> '' THEN ?5 ELSE birth_date END,
                address    = CASE WHEN ?6 <> '' THEN ?6 ELSE address END,
                family     = CASE WHEN ?7 <> '' THEN ?7 ELSE family END,
                school     = CASE WHEN ?8 <> '' THEN ?8 ELSE school END,
                updated_at = datetime('now')
             WHERE id = ?1",
            params![id, full_name.unwrap_or(""), group, email, birth_date, address, family, school],
        )?;
        if !custom.is_empty() {
            columns::set_values_conn(&conn, id, custom)?;
        }
        if let Some(groups) = &row.subject_groups {
            save_subject_groups_conn(&conn, id, groups)?;
        }
        result.students_updated += 1;
        return Ok(Some(id));
    }

    // Создаём нового. external_id генерируем, если его нет.
    let eid = match external_id {
        Some(e) => e.to_string(),
        None => format!("AUTO-{:04}", conn.query_row("SELECT COUNT(*) FROM students", [], |r| r.get::<_, i64>(0))? + 1),
    };
    let name = full_name.unwrap_or(&eid).to_string();

    conn.execute(
        "INSERT INTO students(external_id, full_name, group_name, email, birth_date, address, family, school)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![eid, name, group, email, birth_date, address, family, school],
    )?;
    let id = conn.last_insert_rowid();
    columns::apply_defaults_conn(&conn, id)?;
    if !custom.is_empty() {
        columns::set_values_conn(&conn, id, custom)?;
    }
    if let Some(groups) = &row.subject_groups {
        save_subject_groups_conn(&conn, id, groups)?;
    }
    result.students_created += 1;
    Ok(Some(id))
}

fn insert_activity(db: &Db, student_id: i64, row: &ImportRow) -> Result<i64> {
    insert_activity_with_details(db, student_id, row, &Value::Null)
}

fn insert_activity_with_details(
    db: &Db,
    student_id: i64,
    row: &ImportRow,
    details: &Value,
) -> Result<i64> {
    use crate::labels;
    let conn = db.conn();
    let has = |o: &Option<String>| o.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);

    // Тип записи: явный, иначе выводим из заполненных полей.
    let kind = match row.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(k) => labels::kind_from(k),
        None if row.grade.is_some() && row.score.is_none() => "grade".to_string(),
        None if has(&row.reason) => "absence".to_string(),
        None => "task".to_string(),
    };

    let subject = row.subject.clone().unwrap_or_default().trim().to_string();
    let category = labels::norm_category(&kind, row.category.as_deref().unwrap_or(""));
    let level = row.level.clone().unwrap_or_default().trim().to_string();
    let comment = row.comment.clone().unwrap_or_default().trim().to_string();
    let reason = row.reason.clone().unwrap_or_default().trim().to_string();

    let title = match row.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => t.to_string(),
        None => match kind.as_str() {
            "absence" => "Пропуск занятия".to_string(),
            "portfolio" if !category.is_empty() => category.clone(),
            "portfolio" => "Достижение".to_string(),
            "behavior" if !category.is_empty() => category.clone(),
            "behavior" => "Запись о поведении".to_string(),
            "meal" if !category.is_empty() => category.clone(),
            "meal" => "Питание".to_string(),
            "grade" => format!("Оценка: {}", if subject.is_empty() { "без предмета" } else { &subject }),
            k => labels::kind_ru(k).to_string(),
        },
    };

    // Баллы — только для учебных работ; у пропусков/портфолио/поведения их нет.
    let academic = !matches!(kind.as_str(), "absence" | "portfolio" | "behavior" | "meal");
    let max_score = row.max_score.filter(|m| *m > 0.0).filter(|_| academic);
    let score = row.score.filter(|_| max_score.is_some());
    let grade = row.grade.filter(|g| (1..=5).contains(g));

    let occurred_at = match row.occurred_at.as_ref().map(|s| s.trim()) {
        Some(s) if !s.is_empty() => normalize_date(s),
        _ => chrono_now(),
    };

    // Статус: у пропуска — уважительный/неуважительный.
    let (status, amount) = if kind == "absence" {
        let excused = row
            .excused
            .as_deref()
            .and_then(labels::parse_bool)
            .or_else(|| {
                row.status.as_deref().map(labels::status_from).and_then(|s| match s.as_str() {
                    "excused" => Some(true),
                    "unexcused" => Some(false),
                    _ => None,
                })
            })
            .unwrap_or_else(|| labels::reason_is_excused(&reason));
        (
            if excused { "excused" } else { "unexcused" }.to_string(),
            row.amount.filter(|a| *a > 0.0).unwrap_or(1.0),
        )
    } else {
        (
            row.status
                .as_deref()
                .map(labels::status_from)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| if kind == "meal" { "ate" } else { "done" }.to_string()),
            1.0,
        )
    };

    let details_json = if details.is_null() {
        "{}".to_string()
    } else {
        serde_json::to_string(details).unwrap_or_else(|_| "{}".into())
    };
    conn.execute(
        "INSERT INTO activities(student_id, kind, title, subject, score, max_score,
                                grade, status, duration_min, occurred_at, details,
                                reason, category, level, comment, amount)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            student_id,
            kind,
            title,
            subject,
            score,
            max_score,
            grade,
            status,
            row.duration_min,
            occurred_at,
            details_json,
            reason,
            category,
            level,
            comment,
            amount
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

fn normalize_date(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        return chrono_now();
    }
    // Уже похоже на ISO.
    if s.len() >= 10 && s.chars().take(4).all(|c| c.is_ascii_digit()) {
        let base = &s[..10];
        let rest = if s.len() > 10 {
            s[10..].trim_start_matches(['T', ' '])
        } else {
            ""
        };
        let time = if rest.is_empty() {
            "00:00:00".to_string()
        } else if rest.len() >= 8 && rest.contains(':') {
            rest[..8].to_string()
        } else {
            "00:00:00".to_string()
        };
        return format!("{base} {time}");
    }
    // ISO 8601 с таймзоном — упростим.
    if let Some((d, t)) = s.split_once('T') {
        let t = t.split(['+', 'Z']).next().unwrap_or(t);
        return normalize_date(&format!("{d} {t}"));
    }
    chrono_now()
}

fn chrono_now() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Удалить все данные об учениках (для режима «заменить»).
pub fn clear_all(db: &Db) -> Result<()> {
    let conn = db.conn();
    conn.execute_batch(
        "DELETE FROM analyses; DELETE FROM activities; DELETE FROM student_groups; DELETE FROM students;",
    )?;
    Ok(())
}
