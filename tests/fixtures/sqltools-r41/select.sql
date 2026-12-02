--test
SELECT /*+hint*/
	* FROM dual;

/*test*/
SELECT /*+hint*/
	* FROM dual;

SELECT --+hint
    *
FROM dual;

SELECT *
FROM employees
WHERE department = 'Sales' AND (salary > 50000 OR hire_date > '2022-01-01');

SELECT *
FROM employees
WHERE salary > 50000
    OR hire_date > '2022-01-01';

SELECT *
FROM customers
WHERE (country = 'USA' AND state IN ('CA', 'NY'))
    OR (country = 'Canada' AND province = 'Ontario');

-- JOIN examples
SELECT
    e.employee_id,
    e.first_name,
    d.department_name
FROM employees e
LEFT OUTER JOIN departments d
    ON e.department_id = d.department_id;

SELECT T1.d, T2.c, t1.*
FROM T1, T2
WHERE T1.x = T2.x(+);

SELECT T1.m, LV.n
FROM T1,
    LATERAL(SELECT T2.n FROM T2 WHERE T1.h = 11 and T1.y = T2.y)(+) LV
WHERE T1.q > 3;

SELECT T1.c, T2.d
FROM T1
FULL OUTER JOIN T2
    ON T1.x = T2.y;

-- CASE examples
SELECT
  CASE (2-1)
  WHEN 1 THEN 'False'
  WHEN 2 THEN 'True'
  END col1
FROM dual;

SELECT
  CASE
    CASE 1
      WHEN 1
      THEN 1
      ELSE 2
    END
  WHEN 1 THEN 'False'
  WHEN 2 THEN 'True'
  END col1
FROM dual;

SELECT
    CASE
        WHEN column1 = TO_CHAR(sysdate, 'yyyy') then 'up_year'
        ELSE 'past_year'
    END AS "My Year",
    col2,
    CASE
        WHEN column1 = TO_CHAR(sysdate, 'yyyy') then 'up_year'
        ELSE 'past_year'
    END AS "My Year"
FROM tab
/

SELECT
  CASE        -- comment
    WHEN REQUESTS.grade_id = 1 THEN (
        CASE
          WHEN ((date_completed - date_submitted) * 24 * 60) <= 30 THEN 'Yes'
          ELSE 'No'
        END
      )
    ELSE      -- comment
      CASE    -- comment
        WHEN REQUESTS.grade_id = 2 THEN (
              -- comment
            CASE
              WHEN ((date_completed - date_submitted) * 24 * 60) <= 120 THEN 'Yes'
              ELSE 'No'
            END
          )
        ELSE  -- comment
          CASE
            WHEN REQUESTS.grade_id = 3 THEN (
              -- comment
                CASE
                  WHEN ((date_completed - date_submitted) * 24 * 60) <= 14400 THEN 'Yes'
                  ELSE 'No'
                END
              )
          END
      END     -- comment
  END                                                                                   in_SLA
FROM tab;

SELECT CASE WHEN SYSDATE >= DATE'2026-01-01' THEN 'Current year' END FROM dual;


    SELECT /*+rule*/
        -1,
        -2 col,
        col col_alias,
        col "col alias",
        -- end line comment
        col as col_alias,
        -- end line comment
        col as "col alias",
        -- end line comment
        tab.col,
        /* comments */
        func(col),
        /* comments comments comments comments comments comments comments comments comments comments comments comments comments comments */
        tab.col col_alias,
        /* comments comments comments comments comments comments comments comments comments comments comments comments comments comments */
        /* comments comments comments comments comments comments comments comments comments comments comments comments comments comments */
        /* comments comments comments comments comments comments comments comments comments comments comments comments comments comments */
        func(col) col_alias,
        /* comments comments comments comments comments comments comments comments comments comments comments comments comments comments
        comments comments comments comments comments comments comments comments comments comments comments comments comments comments
        comments comments comments comments comments comments comments comments comments comments comments comments comments comments
        */
        tab.col as col_alias,
        func(col) as col_alias,
        (select 1 from dual) col_alias,
        (select 1, 2, 3, 4, 5, 6, 7, 8, 9 from dual) col_alias
    from dual
    /


SELECT *
FROM employees
WHERE salary BETWEEN 2000 AND 3000
    AND id > 1000
ORDER BY employee_id;

SELECT --+hint
  employee_id   as emp_id,  -- PK
                            -- extra one
  first_name    as name,    -- given name
  department_id AS dept     -- FK to departments
FROM ...
/

SELECT --+hint
  (SELECT 1 FROM dual) AS "1",     -- subquery
  employee_id          AS emp_id,  -- cmt
  first_name           AS name,    -- cmt
  department_id        AS dept     -- cmt
FROM employees                     -- 1 endline comment;
/

SELECT --+hint
  (
    SELECT                                   --+hint
      (SELECT 1 FROM dual) AS "1",           -- subquery
      employee_id          AS emp_id,        -- cmt
      first_name           AS name,          -- cmt
      department_id        AS dept           -- cmt
    FROM employees                           -- 1 endline comment
                                             -- 2 endline comment
  )                                      q,  --test
  1                                   as w,
  2                                   as r
FROM (
    SELECT                                   --+hint
      (SELECT 1 FROM dual) AS "1",           -- subquery
      employee_id          AS emp_id,        -- cmt
      first_name           AS name,          -- cmt
      department_id        AS dept           -- cmt
    FROM employees                           -- 1 endline comment
                                             -- 2 endline comment
  );

SELECT -1, -2 FROM dual;

SELECT
    1,
    1.23E4,
    'Hello World',
    +2,
    -1000,
    -1.23E4,
    -1.23E-4,
    'Oracle''s Database',
    q'[This is Oracle's text literal]' /*comment*/
FROM dual;
/

SELECT
    'This is Oracles
    text literal' mline_column1
FROM dual;

SELECT
    'This is Oracle''s
    text literal' mline_column1,
    q'[This is Oracle's
    text literal]' mline_column2
FROM dual;

WITH cte_name AS (
    -- Your subquery here
    SELECT column1, column2
    FROM table_name
    WHERE condition
)
SELECT *
FROM cte_name
WHERE another_condition;

WITH dept_avg AS (
    SELECT department_id, AVG(salary) AS avg_salary
    FROM employees
    GROUP BY department_id
),
above_avg AS (
    SELECT e.employee_id, e.first_name, e.salary, e.department_id
    FROM employees e
    JOIN dept_avg d ON e.department_id = d.department_id
    WHERE e.salary > d.avg_salary
)
SELECT *
FROM above_avg
ORDER BY department_id, salary DESC;

WITH RECURSIVE emp_hierarchy (employee_id, manager_id, level_no) AS (
    SELECT employee_id, manager_id, 1
    FROM employees
    WHERE manager_id IS NULL  -- Top-level managers
    UNION ALL
    SELECT e.employee_id, e.manager_id, eh.level_no + 1
    FROM employees e
    JOIN emp_hierarchy eh ON e.manager_id = eh.employee_id
)
SELECT *
FROM emp_hierarchy
ORDER BY level_no, employee_id;

WITH emp AS (
    SELECT employee_id
    FROM employees
)
SELECT *
FROM emp;

SELECT
    order_id,
    Sum(quantity * unit_price) AS total_value
FROM order_items
GROUP BY order_id, order_id
HAVING 1 = 2
    AND 2 = 1;

SELECT column1, column2 FROM table1
UNION ALL
SELECT column1, column2 FROM table2
MINUS
SELECT column1, column2 FROM table3
INTERSECT
SELECT column1, column2 FROM table4
/

select
    num,
    string,
    '''' || string || '''' as string_2,
    substr(string, 1, 5)      val_1,
    substr(string, 6, 5)      val_2,
    substr(string, 11, 5)     val_3
from t1
where data_set = 'Fixed Format'
order by num;

SELECT
    A.*,
    LAG(SA_Employee_ID, 1) OVER(PARTITION BY TOR_ID ORDER BY TOSA_ID)  previousApprover,
    LEAD(SA_Employee_ID, 1) OVER(PARTITION BY TOR_ID ORDER BY TOSA_ID) previousApprover
FROM TimeOffSupervisorApproval A
/

-- space between > and (
select
    ps_partkey,
    sum(ps_supplycost * ps_availqty) as value
from partsupp, supplier, nation
where ps_suppkey = s_suppkey
    and s_nationkey = n_nationkey
    and n_name = ':1'
group by ps_partkey
having sum(ps_supplycost * ps_availqty) >= (
        select sum(ps_supplycost * ps_availqty) * :2
        from partsupp, supplier, nation
        where ps_suppkey = s_suppkey
            and s_nationkey = n_nationkey
            and n_name = ':1'
    )
order by value desc;

SELECT ((2 + 1) /(3 - 4) * 5 / 6) /((2 + 1) /(3 - 4) * 5 / 6)
FROM dual;

-- indent before and / or in case when
select
  l_shipmode,
  sum(
    case
      when o_orderpriority = '1-URGENT'
        or o_orderpriority = '2-HIGH'
      then 1
      else 0
    end
  )                                                     as high_line_count,
  sum(
    case
      when o_orderpriority <> '1-URGENT'
        and o_orderpriority <> '2-HIGH'
      then 1
      else 0
    end
  )                                                     as low_line_count,
  case
    when (
      status = 'active'
      and last_login > current_date - interval '30 days'
    )
      then 'Engaged'
    when status = 'inactive'
      then 'Dormant'
    else 'Unknown'
  end
from orders, lineitem
where o_orderkey = l_orderkey
  and l_shipmode in (':1', ':2')
  and l_commitdate < l_receiptdate
  and l_shipdate < l_commitdate
  and l_receiptdate >= date ':3'
  and l_receiptdate < date ':3' + interval '1' year
group by l_shipmode
order by l_shipmode;

-- handle between and in where properly
select
    sum(l_extendedprice *(1 - l_discount)) as revenue
from lineitem, part
where (
        p_partkey = l_partkey
        and p_brand = ':1'
        and p_container in ('SM CASE', 'SM BOX', 'SM PACK', 'SM PKG')
        and l_quantity >= :4
        and l_quantity <= :4 + 10
        and p_size between 1
        and 5
        and l_shipmode in ('AIR', 'AIR REG')
        and l_shipinstruct = 'DELIVER IN PERSON'
    )
    or (
        p_partkey = l_partkey
        and p_brand = ':2'
        and p_container in ('MED BAG', 'MED BOX', 'MED PKG', 'MED PACK')
        and l_quantity >= :5
        and l_quantity <= :5 + 10
        and p_size between 1
        and 10
        and l_shipmode in ('AIR', 'AIR REG')
        and l_shipinstruct = 'DELIVER IN PERSON'
    )
    or (
        p_partkey = l_partkey
        and p_brand = ':3'
        and p_container in ('LG CASE', 'LG BOX', 'LG PACK', 'LG PKG')
        and l_quantity >= :6
        and l_quantity <= :6 + 10
        and p_size between 1
        and 15
        and l_shipmode in ('AIR', 'AIR REG')
        and l_shipinstruct = 'DELIVER IN PERSON'
    );

-- nested between
SELECT *
FROM dual
WHERE 1 BETWEEN 1 AND (CASE WHEN 2 BETWEEN 2 AND 3 THEN 2 END)
    AND 1 BETWEEN (CASE WHEN 2 BETWEEN 2 AND 3 THEN 1 END)
    AND 2
/

SELECT *
FROM dual
WHERE 1 BETWEEN (CASE WHEN 2 BETWEEN 2 AND 3 THEN 1 END)
          AND 2
/


-- INTO clause test 1
SELECT
  e.employee_id,
  e.first_name
INTO
  :employee_id,
  :first_name
FROM employees e
LEFT OUTER JOIN departments d
  ON e.department_id = d.department_id;

-- INTO clause test 2
SELECT
  e.employee_id, e.first_name, e.title, e.sal, d.department_id,
  d.department_name, e.employee_id, e.first_name, e.title, e.sal,
  d.department_id, d.department_name, e.employee_id, e.first_name, e.title,
  e.sal, d.department_id, d.department_name
INTO
  :employee_id, :first_name, :title, :sal, :department_id,
  :department_name, :employee_id, :first_name, :title, :sal,
  :department_id, :department_name, :employee_id, :first_name, :title,
  :sal, :department_id, :department_name
FROM employees e
LEFT OUTER JOIN departments d
  ON e.department_id = d.department_id;

-- UNION linked lists
SELECT
  customer_id, first_name, last_name, email, phone_number, city, state,
  postal_code, country, account_status, loyalty_level, loyalty_points,
  registration_date, last_update_date, segment_code, region_code, risk_score,
  credit_limit, account_balance, preferred_language
FROM customer_master
UNION ALL
SELECT
  cust_id, fname, lname, email_addr, phone,
  city_name, state_code, zip_code,
  country_name, status, loyalty_tier, points, created_on, updated_on, seg_code,
  reg_code, risk_val, limit_amt, balance_amt, lang_pref
FROM customer_archive
MINUS
SELECT
  id, given_name, family_name, contact_email, contact_phone, town, province,
  zip, nation, acct_status, tier, reward_points, reg_date, upd_date, segment,
  region, 'LOW' risk, credit_cap, balance, 'English' language_pref
FROM customer_blacklist
INTERSECT
SELECT
  cust_id, first_nm, last_nm, email, phone, city, state, postal, country,
  status, loyalty_lvl, points_total, reg_dt, upd_dt, seg, reg, risk_score,
  credit_max, acct_bal, lang
FROM customer_verified
/
