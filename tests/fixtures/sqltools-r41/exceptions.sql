begin
  null;
exception
  when no_data_found then null;
  when dup_val_index then null;
end;
/
