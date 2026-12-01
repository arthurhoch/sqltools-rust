--example 1
UPDATE /*+hint*/ emp e
 SET
    e.empno = 1,
    e.ename = (SELECT 'SMITH' FROM dual),
    e.job   = (
      SELECT
        'some good job position' some_good_job_position
      FROM dual
    ),
    e.sal   = CASE e.sal WHEN 800 THEN 810 ELSE 790 END
  WHERE e.empno = -1;

--example 2
UPDATE --+hint
  employees e
 SET
    e.salary        = 5000,
    e.department_id = 3
  WHERE employee_id = 101
  RETURNING salary, department_id
  INTO :salary, :department_id;

--example 3
UPDATE employees e
 SET
    (e.salary, e.department_id) = (
      SELECT s.new_salary, s.new_department_id
      FROM salary_updates s
      WHERE e.employee_id = s.employee_id
    )
  WHERE EXISTS (
      SELECT 1
      FROM salary_updates s
      WHERE e.employee_id = s.employee_id
    );

--example 4
UPDATE people p
 SET
    VALUE(p) = person_t('Mike', 'Johnson', 40)
  WHERE p.first_name = 'John';

--example 5
UPDATE people p
 SET
    VALUE(p) = (
      SELECT person_t(first_name, last_name, age +1)
      FROM people
      WHERE first_name = 'Jane'
    )
  WHERE p.first_name = 'Jane';

--example 6
UPDATE employees e
 SET
    e.employee_id  = CASE 1 WHEN 1 THEN 1 ELSE 0 END,
    salary         =
      CASE
        WHEN e.empno = 2
          THEN TO_NUMBER('ABC') -- will cause conversion error
        ELSE salary +500
      END,
    e.depatment_id = CASE 1 WHEN 1 THEN 1 ELSE 0 END
LOG ERRORS INTO ERR$_EMPLOYEES('UPDATE_SALARY_ERROR')
  REJECT LIMIT UNLIMITED;