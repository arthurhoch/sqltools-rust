MERGE INTO people_target pt
USING people_source ps
ON    (pt.person_id = ps.person_id)
WHEN MATCHED THEN UPDATE
  SET pt.first_name = ps.first_name,
      pt.last_name = ps.last_name,
      pt.title = ps.title;

MERGE INTO people_target pt
USING people_source ps
ON    (pt.person_id = ps.person_id)
WHEN NOT MATCHED THEN INSERT
  (pt.person_id, pt.first_name, pt.last_name, pt.title)
  VALUES (ps.person_id, ps.first_name, ps.last_name, ps.title);

MERGE INTO people_target pt
USING people_source ps
ON    (pt.person_id = ps.person_id)
WHEN MATCHED THEN UPDATE
  SET pt.first_name = ps.first_name,
      pt.last_name = ps.last_name,
      pt.title = ps.title
WHEN NOT MATCHED THEN INSERT
  (pt.person_id, pt.first_name, pt.last_name, pt.title)
  VALUES (ps.person_id, ps.first_name, ps.last_name, ps.title);


MERGE INTO people_target pt
USING people_source ps
ON    (pt.person_id = ps.person_id)
WHEN MATCHED THEN UPDATE
  SET pt.first_name = ps.first_name,
      pt.last_name = ps.last_name,
      pt.title = ps.title
  DELETE where pt.title  = 'Mrs.'
WHEN NOT MATCHED THEN INSERT
  (pt.person_id, pt.first_name, pt.last_name, pt.title)
  VALUES (ps.person_id, ps.first_name, ps.last_name, ps.title)
  WHERE ps.title = 'Mr';

MERGE INTO people_target pt
   USING (SELECT :person_id  AS person_id,
                 :first_name AS first_name,
                 :last_name  AS last_name,
                 :title      AS title FROM DUAL) ps
   ON (pt.person_id = ps.person_id)
WHEN MATCHED THEN UPDATE
SET pt.first_name = ps.first_name,
    pt.last_name = ps.last_name,
    pt.title = ps.title
WHEN NOT MATCHED THEN INSERT
    (pt.person_id, pt.first_name, pt.last_name, pt.title)
    VALUES (ps.person_id, ps.first_name, ps.last_name, ps.title)
RETURNING first_name, last_name INTO :first_name, :last_name
;

MERGE INTO (SELECT * FROM member_staging WHERE last_name LIKE 'K%') x
USING (SELECT member_id, first_name, last_name, rank FROM members) y
ON (x.member_id = y.member_id)
WHEN MATCHED THEN
    UPDATE SET x.first_name = y.first_name,
                        x.last_name = y.last_name,
                        x.rank = y.rank
    WHERE x.first_name <> y.first_name OR
           x.last_name <> y.last_name OR
           x.rank <> y.rank
WHEN NOT MATCHED THEN
    INSERT(x.member_id, x.first_name, x.last_name, x.rank)
    VALUES(y.member_id, y.first_name, y.last_name, y.rank)

RETURNING member_id, first_name, last_name, rank INTO :member_id, :first_name, :last_name, :rank

LOG ERRORS INTO ERR$_MEMBER_STAGING('merge_member_staging_ERROR')
  REJECT LIMIT UNLIMITED;

-- brick formatting
MERGE INTO (
  SELECT columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN
  FROM people_target
  WHERE 1=1
) pt
USING (
  SELECT columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN
  FROM people_source ps
  WHERE 1=1
)
ON    (pt.person_id = ps.person_id)
WHEN MATCHED THEN UPDATE
  SET pt.first_name = ps.first_name,
      pt.last_name = ps.last_name,
      pt.title = ps.title
WHEN NOT MATCHED THEN INSERT
  (columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN)
  VALUES (columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN)
  RETURNING columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN,columnN
  INTO :varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN,:varN
  ;
