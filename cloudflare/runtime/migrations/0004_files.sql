-- The files of the sandboxes, for the Containers of a resource
-- (contract 09 §4.6): the binding of the bucket the sandboxes keep
-- their transfers and their store in, or nothing. A release before
-- this one writes no value, which is nothing.
ALTER TABLE resources ADD COLUMN files TEXT;
