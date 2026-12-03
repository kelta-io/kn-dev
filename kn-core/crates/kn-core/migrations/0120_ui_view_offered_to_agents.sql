-- Kn-dev spec p8/10 R1: an admin offers a view of area app or portal to agents. kn-mcp's
-- show_view lists the offered views the caller may open; core admits one on the meet
-- (core-authz `views::Views::admit_for_agent`).
ALTER TABLE ui_view ADD COLUMN offered_to_agents boolean NOT NULL DEFAULT false;
