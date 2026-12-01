DELETE FROM product_descriptions
WHERE language_id = 'AR';

DELETE /*hint*/ FROM product_descriptions
WHERE language_id = 'AR';

DELETE --hint
  FROM product_descriptions
WHERE language_id = 'AR';

DELETE --hint
  product_descriptions
WHERE language_id = 'AR';

DELETE FROM employees
WHERE job_id = 'SA_REP'
  AND commission_pct <.2;

DELETE FROM (SELECT * FROM employees)
WHERE job_id = 'SA_REP'
  AND commission_pct <.2;

DELETE FROM hr.locations @ remote -- @!!!
WHERE location_id > 3000;

DELETE FROM sales PARTITION(sales_q1_1998)
WHERE amount_sold > 1000;

DELETE FROM employees
WHERE job_id = 'SA_REP'
  AND hire_date + TO_YMINTERVAL('01-00') < SYSDATE
RETURNING salary INTO :bnd1;

DELETE FROM employees
WHERE job_id = 'SA_REP'
  AND hire_date + TO_YMINTERVAL('01-00') < SYSDATE
RETURNING col1, col1, col1, col1
  INTO :bnd1, :bnd1, :bnd1, :bnd1;

DELETE FROM employees
WHERE job_id = 'SA_REP'
  AND hire_date + TO_YMINTERVAL('01-00') < SYSDATE
  RETURNING
    col1,
    col1,
    col1,
    col1,
    col1,
    col1
  INTO
    :bnd1,
    :bnd1,
    :bnd1,
    :bnd1,
    :bnd1,
    :bnd1,
    ;

DELETE (SELECT * FROM product_price_history)
WHERE currency_code = 'EUR';

DELETE product_price_history pp
WHERE (product_id, currency_code, effective_from_date) IN (
    SELECT product_id, currency_code, Max(effective_from_date) FROM product_price_history
    GROUP BY product_id, currency_code
  );

SELECT product_id, currency_code, Max(effective_from_date)
FROM product_price_history
GROUP BY product_id, currency_code;

DELETE product_price_history partition(p1);

DELETE FROM employees e
WHERE EXISTS (
    SELECT 1
    FROM inactive_employees i
    WHERE i.employee_id = e.employee_id
  )
  AND e.department_id IN (
    SELECT department_id
    FROM departments
    WHERE location = 'Chicago'
  ) WITH READ ONLY;