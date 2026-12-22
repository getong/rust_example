use anyhow::Result;
use sail_example::SailClient;

pub async fn run(client: &mut SailClient) -> Result<()> {
  super::show(
    client,
    "基础：生成数据、过滤、表达式",
    "
    SELECT id, id * id AS squared,
           CASE WHEN id % 4 = 0 THEN 'multiple_of_4' ELSE 'even' END AS label
    FROM range(12)
    WHERE id % 2 = 0
    ORDER BY id
  ",
  )
  .await?;
  super::show(
    client,
    "基础：NULL、字符串和条件表达式",
    "
    SELECT id, UPPER(TRIM(name)) AS normalized_name,
           COALESCE(score, 0) AS score,
           CASE WHEN score IS NULL THEN 'missing'
                WHEN score >= 80 THEN 'pass' ELSE 'retry' END AS result
    FROM VALUES (1, ' alice ', 90), (2, 'Bob', CAST(NULL AS INT)), (3, ' carol', 65)
         AS students(id, name, score)
    ORDER BY id
  ",
  )
  .await?;
  Ok(())
}
