-- ============================================================================
-- PL/SQL FORMATTER TEMPLATE
-- ----------------------------------------------------------------------------
-- Purpose: exercise every PL/SQL construct the new formatter must support.
-- Instructions: reformat EACH block below the way you want the formatter to
-- produce it (indentation, blank lines, alignment). Leave the "-- INPUT"
-- comment above each block as a section marker. Feel free to add variants.
-- The SQL (DML) formatting inside these blocks already works -- focus your
-- edits on PL/SQL-specific indentation (DECLARE/BEGIN/END, IF, LOOP, etc.)
-- ============================================================================


-- INPUT 1: minimal anonymous block
begin
  null;
end;
/

begin
  null;
exception
  when no_data_found then null;
  when dup_val_index then null;
end;
/


-- INPUT 2: anonymous block with DECLARE section (scalar vars, constants, %TYPE)
-- note: variables types are aligned
declare
  v_id                  number;
  v_name                varchar2(100)       := 'x';
  c_max_rows   constant number              := 100;
  c_max_rows_2          /*constant*/ number := 100;
  c_max_rows_3 --constant
      number := 100;
  v_emp_id emp.employee_id%type;
  v_row    emp%rowtype;
  e        exception;
  pragma   exception_init(e, -20001);
begin
  v_id := 1;
  <<label1>>
  -- test
      v_name := get_name(id => '1234567890');
  -- test
      v_name := get_name(id => '1234567890');
  <<label2>>
  null;
end;
/

declare
  --test
  cursor c_emp (p_dept_id number) is
  --test
  select employee_id, last_name from emp where department_id = p_dept_id;
begin
  --test
  null;
  --test
end;
/

declare
  /*test*/
  cursor c_emp (p_dept_id number) is
  /*test*/
  select employee_id, last_name from emp where department_id = p_dept_id;
begin
  /*test*/
  null;
  /*test*/
end;
/


-- INPUT 3: DECLARE with cursor, record type, table/collection type
declare
  --note: empty line after cursors, types declarations or nested procedures/fuctions, should be configurable
  cursor c_emp (p_dept_id number) IS
    -- note: use sql formatter rules for select
    select employee_id, last_name
      from emp where department_id = p_dept_id;

  type t_emp_rec is
    record (id number, name varchar2(50));
  --note: for longer list of columns, longer than threshold parameter
  --
  type t_emp_rec_ext is
    record (
      id         number,
      name       varchar2(50),
      decription clob
    );

  type t_emp_tab is
    table of t_emp_rec index by binary_integer;

  type id_list_t is table of number;
  type fixed_arr is varray(10) of varchar2(50);

  v_rec t_emp_rec;
  v_tab t_emp_tab;

  --note: nested procedure
  procedure deposit (
    account  IN OUT Balance,
    amount   IN     Balance
  ) IS
  begin
    account  := account + amount;
    deposits := deposits + 1;
  end;

begin
  open c_emp(10);
  fetch c_emp into v_rec;
  close c_emp;
end;
/

declare
  procedure deposit1 (
    account  in out Balance,
    amount   in     Balance
  ) is
    function test return boolean is
    begin
      return true;
    end;
  begin
    if test then
      account  := account + amount;
      :deposits := deposits + 1;
    end if;
  end;
begin
  begin
    deposit1(:account, 100);
  end;
end;
/

-- INPUT 4: exception section, user-defined exception, RAISE, RAISE_APPLICATION_ERROR
declare
  e_custom_error exception;
  pragma exception_init(e_custom_error, -20001);
begin
  if 1 = 2 then
    raise e_custom_error;
  end if;
exception
  when e_custom_error then
    dbms_output.put_line('custom');
  when no_data_found then
    null;
  when others then
    raise_application_error(-20002, 'unexpected error');
end;
/


-- INPUT 5: IF / ELSIF / ELSE / END IF nesting
begin
  if v_id = 1 then
    dbms_output.put_line('one');
  elsif v_id = 2 then
    dbms_output.put_line('two');
  elsif v_id = 3 then
    if v_name = 'x' then
      dbms_output.put_line('three-x');
    else
      dbms_output.put_line('three');
    end if;
  else
    dbms_output.put_line('other');
  end if;
end;
/


-- INPUT 6: basic LOOP / EXIT WHEN
begin
  loop
    v_id := v_id + 1;
    exit when v_id > 10;
  end loop;
end;
/


-- INPUT 7: WHILE LOOP
begin
  while v_id < 10 loop
    v_id := v_id + 1;
  end loop;
end;
/

begin
  for buff in (
    select * from all_tables
  ) loop
    null;
  end loop;

  for buff in (
    select *
    from all_tables
    where table_name like 'D%'
      and tablespace_name like 'U%'
  ) loop
    null;
  end loop;
end;
/

-- INPUT 8: numeric FOR LOOP and REVERSE FOR LOOP
begin
  /*block comments*/
  <<outer_loop>>
  for i in 1..10 loop
    dbms_output.put_line(i);
    <<next_i>>
    null;
  end loop;
  --note: empty line between consecutive flow control construction like loop/if/switch/nested block, configuracle
  for i in reverse 1..10 loop
    for j in reverse 1..10 loop
      dbms_output.put_line(i||'*'||'j');
    end loop;
  end loop;
end;
/


-- INPUT 9: cursor FOR LOOP (implicit cursor)
begin
  for r in (
    --note: use sql formatter rules
    select employee_id, last_name
    from emp
    where department_id = 10
  ) loop
    dbms_output.put_line(r.last_name);
  end loop;
end;
/


-- INPUT 10: nested blocks, labels, GOTO, CONTINUE
begin
  <<outer_loop>>
  for i in 1..5 loop
    for j in 1..5 loop
      if j = 3 then
        goto next_i;
      end if;
      if j = 4 then
        continue outer_loop;
      end if;
      dbms_output.put_line(i || ',' || j);
    end loop;
    <<next_i>>
    null;
  end loop;
end;
/


-- INPUT 11: nested declare/begin/end sub-block inside a block
begin
  declare
    v_local number := 5;
  begin
    v_local := v_local + 1;
  exception
    when others then
      null;
  end;
end;
/


-- INPUT 12: CREATE OR REPLACE PROCEDURE with parameter list, defaults, IS vs AS
create or replace procedure proc_example (
  p_id    in number,
  p_name  in varchar2 default 'unknown',
  p_out   out number,
  p_inout in out varchar2
)
is
  v_local number;
begin
  --note: use sql formatter rules
  select count(*)
  into v_local
  from emp
  where employee_id = p_id;

  p_out := v_local;
exception
  when others then
    raise;
end proc_example;
/


-- INPUT 13: CREATE OR REPLACE FUNCTION with RETURN type and deterministic clauses
-- note: here we have a short parameter list so format everything in single line
create or replace function func_example (p_id in number) return varchar2 deterministic
is
 v_name varchar2(100);
begin
  select last_name into v_name from emp where employee_id = p_id;
  return v_name;
exception
  when no_data_found then
    return null;
end func_example;
/


-- INPUT 14: CREATE OR REPLACE PACKAGE (spec) with multiple procedures/functions
create or replace package pkg_example authid definer is

  c_default_status constant varchar2(10) := 'ACTIVE';
  --note: same as dleclare section, optional line delimiter before and after type declaration
  type t_id_list is
    table of number index by binary_integer;

  procedure do_something (p_id in number);
  function get_something (p_id in number) return varchar2;

end pkg_example;
/


-- INPUT 15: CREATE OR REPLACE PACKAGE BODY with private + public members
create or replace package body pkg_example authid definer is

  v_private_counter number := 0;
--note: empty line separator between every package procedure and function, empty line after package header and before package end
  procedure private_helper is
  begin
    v_private_counter := v_private_counter + 1;
  end private_helper;

  procedure do_something (p_id in number) is
  begin
    private_helper();
    dbms_output.put_line(p_id);
  end do_something;

  function get_something (p_id in number) return varchar2 is
    v_result varchar2(100);
  begin
    select last_name into v_result from emp where employee_id = p_id;
    return v_result;
  end get_something;

begin
  v_private_counter := 0;
end pkg_example;
/


-- INPUT 16: CREATE OR REPLACE TRIGGER (row-level, BEFORE, WHEN clause, :NEW/:OLD)
create or replace trigger trg_example
  before insert or update on emp
  for each row
  when (new.employee_id is not null)
declare
  v_audit_id number;
begin
  if inserting then
    v_audit_id := 1;
  elsif updating then
    v_audit_id := 2;
  end if;

  :new.last_updated := sysdate;
end trg_example;
/

create or replace trigger trg_insert_course_directory
instead of insert on course_directory
for each row
begin
    -- 1. insert into the parent table (trainers) if the trainer doesn't exist
    merge into trainers t
    using dual on (t.trainer_id = :new.trainer_id)
    when not matched then
        insert (trainer_id, name) values (:new.trainer_id, :new.trainer_name);

    -- 2. insert into the child table (courses)
    insert into courses (course_id, course_name, trainer_id)
    values (:new.course_id, :new.course_name, :new.trainer_id);
end;
/

create or replace trigger new_customer_trg
    instead of insert on vw_customers
    for each row
declare
    l_customer_id number;
begin
    -- insert a new customer first
    insert into customers(name, address, website, credit_limit)
    values(:new.name, :new.address, :new.website, :new.credit_limit)
    returning customer_id into l_customer_id;

    -- insert the contact
    insert into contacts(first_name, last_name, email, phone, customer_id)
    values(:new.first_name, :new.last_name, :new.email, :new.phone, l_customer_id);
end;
/


-- INPUT 17: mixed DML inside PL/SQL block (SELECT INTO, INSERT, UPDATE, DELETE, MERGE)
-- note: use sql formatter rules for every individual sql statement,
--  use empty line as separator between sql statements or following pl/sql expressions.
-- however no emplty line separator when statement is wrapt by control stucture like if/loop which changes indentation
begin
  select employee_id, last_name into v_id, v_name from emp where department_id = 10 and status = 'A' order by last_name;

  insert into emp_log (id, msg, created) values (v_id, 'inserted', sysdate);

  update emp set salary = salary * 1.1 where department_id = 10;

  delete from emp_log where created < sysdate - 30;

  merge into emp_target t using emp_source s on (t.id = s.id)
    when matched then update set t.name = s.name
    when not matched then insert (id, name) values (s.id, s.name);
end;
/


-- INPUT 18: FORALL and BULK COLLECT
begin
  forall i in 1..v_tab.count
    insert into emp_log (id) values (v_tab(i).id);

  --note: need to check if bulk collect does not break existing sql formatter
  select employee_id bulk collect
    into v_tab from emp where department_id = 10;
end;
/


-- INPUT 19: dynamic SQL (EXECUTE IMMEDIATE, USING, INTO)
begin
  execute immediate 'select count(*) from emp where department_id = :1'
    into v_id
    using 10;
  execute immediate 'update emp set salary = :1 where employee_id = :2'
    using 1000, v_id;
end;
/


-- INPUT 20: nested CASE (expression) inside PL/SQL assignment plus CASE statement
-- note: case formatting has to behave exactly as in sql formatter
begin
  v_name := case when true then 'one' end;
end;
/
begin
  v_name := case when true then 'one' end;

  v_val := case
             when 1 then
               case
                 when 1 then 'false'
                 when 2 then 'true'
               end
             when 2 then
               case
                 when 1 then 'false'
                 when 2 then 'true'
               end
           end;

  v_val := case
             when
               case
                 when 1 then 'false-1'
                 when 2 then 'true-2'
               end
             then 1
             when
               case
                 when 11111 then 'false-11111'
                 when 22222 then 'true-22222'
               end
             then 2
           end;
end;
/

begin
  --v_name := case when v_id = 1 then 'one' when v_id = 2 then 'two' else 'other' end;

  case v_id
    when 1 then do_1;
    when 2 then
      case v_id2
        when 1 then do_21;
        when 2 then do_22;
      end case;
    else
      if something ( 1 , 2 , 3 , 4 ) then
        do_else
      end if;
  end case;
end;
/

begin
  case x when 1 then do_a; when 2 then do_b; end case;
end;
/

begin
  case x
    when 1 then do_a;
    when 2 then do_b; do_c;
    else
      long_procedure_call(a, b, c);
      another_call;
  end case;
end;
/

begin
  case x
    when long_condition_1 then
      statement_1;
      statement_2;
    when long_condition_2 then
      statement_3;
    else
      statement_4;
  end case;
end;
/


-- INPUT 21: conditional compilation $IF/$ELSE/$END and $ERROR/$END
CREATE PACKAGE my_debug IS
  debug CONSTANT BOOLEAN := TRUE;
  trace CONSTANT BOOLEAN := TRUE;
END my_debug;
/

create procedure my_proc1 authid definer is
begin
  $IF my_debug.debug $THEN
    DBMS_OUTPUT.put_line('Debugging ON');
  $ELSE
    DBMS_OUTPUT.put_line('Debugging OFF');
  $END
end my_proc1;
/

create procedure my_proc2 authid definer is
begin
  $IF my_debug.trace $THEN
    DBMS_OUTPUT.put_line('Tracing ON');
  $ELSE
    DBMS_OUTPUT.put_line('Tracing OFF');
  $END
end my_proc2;
/

BEGIN
  $IF DBMS_DB_VERSION.VER_LE_10_1 $THEN  -- selection directive begins
    $ERROR 'unsupported database release' $END  -- error directive
  $ELSE
    DBMS_OUTPUT.PUT_LINE (
      'Release ' || DBMS_DB_VERSION.VERSION || '.' ||
      DBMS_DB_VERSION.RELEASE || ' is supported.'
    );
  -- This COMMIT syntax is newly supported in 10.2:
  COMMIT WRITE IMMEDIATE NOWAIT;
  $END  -- selection directive ends
END;
/


-- INPUT 22: long string concatenation with ||
begin
  -- note: lets assume that user already preformatted long strings
    -- however in this case we should check if the current line is not too long (default >80)
    v_msg := 'this is a fairly long piece of text that '
    || 'gets concatenated with ' || v_name || ' and then some more '
    || 'trailing text goes here as well' || ' new line';;
  v_short := 'a' || 'b' || v_c;
  --note: default long parameter list formatting
    raise_application_error(-20001, 'Error processing employee ' || v_id || ': '
    || 'department ' || v_dept || ' is not valid for this operation '
    || 'please contact support');
  --note: alternative long parameter list formatting (enabled in settings)
    raise_application_error(-20001, 'Error processing employee ' || v_id || ': '
    || 'department ' || v_dept || ' is not valid for this operation '
    || 'please contact support');
end;
/


-- INPUT 23: long math / boolean expressions
begin
  --note: split long math expressions by low priority operator + / -
  -- never split (...) on this level but it could be splitted inside of () processing
  v_total := v_base_salary + v_bonus_amount - v_tax_deduction
    + v_overtime_pay * v_overtime_rate - v_pension_contribution
    + v_other_allowance;
  v_result := (
      a_very_long_variable + b_very_long_variable + b_very_long_variable
      + b_very_long_variable + b_very_long_variable + b_very_long_variable
    ) * c_factor;
  lv_bool := v_id > 0 and v_status = 'A' and v_dept_id in(10, 20, 30);
  --note: process simular to sql formatting
  if v_id > 0
    and (
      v_status = 'A'
      and v_dept_id in(10, 20, 30)
      and v_salary between 1000 and 5000
      and v_name is not null
    )
  then
    v_flag := true;
  end if;
  while v_id > 0
    and v_status = 'A'
    and v_dept_id in(10, 20, 30)
    and v_salary between 1000 and 5000
    and v_name is not null
  loop
    null;
  end loop;
  v_result := (
      (v_a + v_b) * (v_c - v_d) / (v_e + v_f) - power(v_g, 2)
      - power(v_g, 2) + mod(v_h, v_i) * sqrt(v_j)
      + mod(v_h, v_i) * sqrt(v_j) + mod(v_h, v_i) * sqrt(v_j)
    );
end;
/


-- INPUT 24: function / procedure call with long parameter list
begin
  --note: default formatting, threshold length = 0 char
  proc_with_many_params(p_id => v_id, p_name => v_name, p_department => v_dept, p_salary => v_salary, p_hire_date => sysdate, p_manager_id => v_mgr_id, p_status => 'ACTIVE');

  --note: default formatting, threshold length > 0 but short enough to force nel line per paramter (could be 1 char)
  proc_with_many_params(
    p_id => v_id,
    p_name => v_name,
    p_department => v_dept,
    p_salary => v_salary,
    p_hire_date => sysdate,
    p_manager_id => v_mgr_id,
    p_status => 'ACTIVE'
  );

  --note: alternative formatting, threshold length = 1 char
  proc_with_many_params(p_id => v_id,
                        p_name => v_name,
                        p_department => v_dept,
                        p_salary => v_salary,
                        p_hire_date => sysdate,
                        p_manager_id => v_mgr_id,
                        p_status => 'ACTIVE');


  --note: alternative formatting 2, with threshold length 40 char
  v_result := func_with_many_params(v_id, v_name, v_dept, v_salary, sysdate,
                                    v_mgr_id, 'ACTIVE', v_extra_flag, v_notes);

  dbms_output.put_line(short_call(v_id));
end;
/


-- INPUT 25: TYPE / TYPE BODY (object type) with constructor, member and static procedures/functions
create or replace type ty_employee as object (
  --note: empty line
  id number,
  name varchar2(100),
  salary number,
  --note: empty line separator between vars and procs
  constructor function ty_employee (p_id in number, p_name in varchar2) return self as result,
  member function get_annual_salary return number,
  member procedure give_raise (p_amount in number),
  static function create_default return ty_employee
  --note: empty line
) not final;

--note generally same as package body
create or replace type body ty_employee as

  --note: empty line
  constructor function ty_employee (p_id in number, p_name in varchar2) return self as result is
  begin
    self.id := p_id;
    self.name := p_name;
    self.salary := 0;
    return;
  end;

  --note: empty line
  member function get_annual_salary return number is
  begin
    return self.salary * 12;
  end;

  --note: empty line
  member procedure give_raise (p_amount in number) is
  begin
    self.salary := self.salary + p_amount;
  end;

  --note: empty line
  static function create_default return ty_employee is
  begin
    return ty_employee(0, 'unknown');
  end;
end;
/

-- INPUT 25b: subtype (inheritance) with overriding member function
create or replace type ty_manager under ty_employee (
  bonus number,
  overriding member function get_annual_salary return number
);
/

create or replace type body ty_manager as
  overriding member function get_annual_salary return number is
  begin
    return (self.salary * 12) + self.bonus;
  end;
end;
/

create or replace type ty_employee as object (
  id number
) not final;

create or replace type body ty_employee as
  null;
end;
/
